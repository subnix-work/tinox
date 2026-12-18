//! Checked component plan for dependency injection (#788).
//!
//! The checker (`resolve_di_providers`, tinox-typecheck) selects providers and reports missing,
//! ambiguous, cyclic and captive (singleton -> request) injections. This module turns its result
//! into the one plan that lowering, eager startup, lifecycle hooks and `tinox explain` consume:
//! each component's scope, request-cache slot and injections (field, provider, provider scope,
//! qualifier), in initialization order (dependencies first). The plan re-checks the graph instead
//! of trusting it: an inconsistency is a hard compile error, never a call to a missing provider
//! symbol or a store into the wrong slot.

use super::{DiComponentInfo, DiScope};
use std::collections::{BTreeMap, HashMap};

/// One `@Inject` field of a planned component.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct PlannedInjection {
    pub(crate) field: String,
    /// The field's declared type: the provider class itself, or an interface it implements.
    pub(crate) declared_type: String,
    pub(crate) provider: String,
    pub(crate) provider_scope: DiScope,
    pub(crate) qualifier: Option<String>,
}

impl PlannedInjection {
    /// The generated function returning the provider's instance: the cached singleton getter or
    /// the request-context factory.
    pub(crate) fn provider_fn(&self) -> String {
        provider_fn(&self.provider, &self.provider_scope)
    }
}

pub(crate) fn provider_fn(class: &str, scope: &DiScope) -> String {
    match scope {
        DiScope::HttpRequest => format!("{class}_di_create"),
        DiScope::Application | DiScope::Startup => format!("{class}_di_get"),
    }
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct PlannedComponent {
    pub(crate) class: String,
    pub(crate) scope: DiScope,
    /// Key of the instance in the per-request cache (`tinox_request_get`/`_put`); the
    /// component's position in declaration order.
    pub(crate) request_slot: usize,
    pub(crate) injections: Vec<PlannedInjection>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct ComponentPlan {
    /// Every component, in declaration order.
    pub(crate) components: Vec<PlannedComponent>,
    /// Initialization order: every component after the providers it injects. Independent
    /// components are ordered by name, dependencies are visited by provider name, so the
    /// order does not depend on how imports were merged.
    pub(crate) order: Vec<String>,
}

impl ComponentPlan {
    pub(crate) fn get(&self, class: &str) -> Option<&PlannedComponent> {
        self.components.iter().find(|c| c.class == class)
    }

    /// Position of a component in the initialization order.
    pub(crate) fn position(&self, class: &str) -> Option<usize> {
        self.order.iter().position(|c| c == class)
    }

    /// `@Startup` components in initialization order.
    pub(crate) fn startup(&self) -> Vec<String> {
        self.order
            .iter()
            .filter(|c| self.get(c).is_some_and(|c| c.scope == DiScope::Startup))
            .cloned()
            .collect()
    }
}

/// A class's planning error.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct PlanError {
    pub(crate) class: String,
    pub(crate) message: String,
}

pub(crate) fn plan_components(components: &[DiComponentInfo]) -> Result<ComponentPlan, PlanError> {
    let scopes: HashMap<&str, &DiScope> = components.iter().map(|c| (c.class_name.as_str(), &c.scope)).collect();
    let mut planned = Vec::with_capacity(components.len());
    for (slot, component) in components.iter().enumerate() {
        if planned.iter().any(|p: &PlannedComponent| p.class == component.class_name) {
            return Err(PlanError { class: component.class_name.clone(), message: format!("component '{}' is declared twice", component.class_name) });
        }
        let mut injections = Vec::with_capacity(component.inject_fields.len());
        for field in &component.inject_fields {
            let Some(provider_scope) = scopes.get(field.provider_class.as_str()) else {
                return Err(PlanError {
                    class: component.class_name.clone(),
                    message: format!(
                        "Missing provider for @Inject '{}.{}': '{}' has no component scope annotation",
                        component.class_name, field.field_name, field.provider_class
                    ),
                });
            };
            if component.scope != DiScope::HttpRequest && **provider_scope == DiScope::HttpRequest {
                return Err(PlanError {
                    class: component.class_name.clone(),
                    message: format!(
                        "Singleton cannot capture request-scoped state: {}.{} -> {}; make the request owner @HttpRequestScoped",
                        component.class_name, field.field_name, field.provider_class
                    ),
                });
            }
            injections.push(PlannedInjection {
                field: field.field_name.clone(),
                declared_type: field.field_type.clone(),
                provider: field.provider_class.clone(),
                provider_scope: (*provider_scope).clone(),
                qualifier: field.qualifier.clone(),
            });
        }
        planned.push(PlannedComponent { class: component.class_name.clone(), scope: component.scope.clone(), request_slot: slot, injections });
    }

    // Depth-first, dependencies first; `on_path` detects a cycle.
    let by_name: BTreeMap<&str, &PlannedComponent> = planned.iter().map(|c| (c.class.as_str(), c)).collect();
    fn visit<'a>(
        class: &'a str,
        by_name: &BTreeMap<&'a str, &'a PlannedComponent>,
        done: &mut Vec<String>,
        path: &mut Vec<&'a str>,
    ) -> Result<(), PlanError> {
        if done.iter().any(|d| d == class) {
            return Ok(());
        }
        if let Some(start) = path.iter().position(|p| *p == class) {
            let mut cycle: Vec<&str> = path[start..].to_vec();
            cycle.push(class);
            return Err(PlanError { class: class.to_string(), message: format!("Cyclic @Inject dependency: {}", cycle.join(" -> ")) });
        }
        path.push(class);
        let mut providers: Vec<&str> = by_name[class].injections.iter().map(|i| i.provider.as_str()).collect();
        providers.sort_unstable();
        providers.dedup();
        for provider in providers {
            visit(provider, by_name, done, path)?;
        }
        path.pop();
        done.push(class.to_string());
        Ok(())
    }
    let mut order = Vec::with_capacity(planned.len());
    for class in by_name.keys() {
        visit(class, &by_name, &mut order, &mut Vec::new())?;
    }
    Ok(ComponentPlan { components: planned, order })
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::DiInjectField;

    fn component(name: &str, scope: DiScope, deps: &[(&str, &str)]) -> DiComponentInfo {
        DiComponentInfo {
            class_name: name.into(),
            scope,
            inject_fields: deps
                .iter()
                .map(|(field, provider)| DiInjectField {
                    field_name: (*field).into(),
                    field_type: (*provider).into(),
                    provider_class: (*provider).into(),
                    qualifier: (*field == "q").then(|| "fast".to_string()),
                })
                .collect(),
        }
    }

    #[test]
    fn plan_orders_dependencies_first_and_records_scope_slot_and_qualifier() {
        let plan = plan_components(&[
            component("Zed", DiScope::Startup, &[("q", "Store"), ("clock", "Clock")]),
            component("Store", DiScope::Application, &[("clock", "Clock")]),
            component("Clock", DiScope::Startup, &[]),
            component("Api", DiScope::HttpRequest, &[("ctx", "Ctx"), ("store", "Store")]),
            component("Ctx", DiScope::HttpRequest, &[]),
        ])
        .unwrap();
        assert_eq!(plan.order, ["Ctx", "Clock", "Store", "Api", "Zed"]);
        assert_eq!(plan.startup(), ["Clock", "Zed"]);
        let zed = plan.get("Zed").unwrap();
        assert_eq!(zed.request_slot, 0);
        assert_eq!(zed.injections[0].qualifier.as_deref(), Some("fast"));
        assert_eq!(zed.injections[0].provider_fn(), "Store_di_get");
        let api = plan.get("Api").unwrap();
        assert_eq!(api.injections[0].provider_fn(), "Ctx_di_create");
        assert_eq!(api.request_slot, 3);
    }

    #[test]
    fn plan_rejects_cycles_missing_providers_and_captive_request_state() {
        let cycle = plan_components(&[
            component("A", DiScope::Application, &[("b", "B")]),
            component("B", DiScope::Application, &[("c", "C")]),
            component("C", DiScope::Application, &[("a", "A")]),
        ])
        .unwrap_err();
        assert_eq!(cycle.message, "Cyclic @Inject dependency: A -> B -> C -> A");

        let missing = plan_components(&[component("A", DiScope::Application, &[("b", "Gone")])]).unwrap_err();
        assert!(missing.message.starts_with("Missing provider for @Inject 'A.b'"), "{}", missing.message);

        let captive = plan_components(&[
            component("A", DiScope::Startup, &[("r", "R")]),
            component("R", DiScope::HttpRequest, &[]),
        ])
        .unwrap_err();
        assert!(captive.message.starts_with("Singleton cannot capture request-scoped state: A.r -> R"), "{}", captive.message);

        // A request component may use singletons; a self-injection is a cycle.
        assert!(plan_components(&[component("R", DiScope::HttpRequest, &[("a", "A")]), component("A", DiScope::Application, &[])]).is_ok());
        let own = plan_components(&[component("A", DiScope::Application, &[("me", "A")])]).unwrap_err();
        assert_eq!(own.message, "Cyclic @Inject dependency: A -> A");
    }
}
