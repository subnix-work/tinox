"""Failure-path checks for documentation publication and bilingual drift."""
import importlib.util
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

SPEC = importlib.util.spec_from_file_location('reference', Path(__file__).resolve().parents[1] / 'scripts/reference.py')
reference = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(reference)


class ReferenceChecks(unittest.TestCase):
    def test_spec_release_is_present_unique_and_current(self):
        heading = '**Compiler release:** 1.2.3\n'
        reference.check_spec_release(heading, '1.2.3')
        for text in ['', heading * 2, heading.replace('1.2.3', '1.2.2')]:
            with self.subTest(text=text), self.assertRaisesRegex(ValueError, 'compiler release'):
                reference.check_spec_release(text, '1.2.3')

    def test_language_index_rejects_missing_duplicate_and_stale_references(self):
        import json

        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            (root / 'docs').mkdir()
            matrix = root / 'tests/fixtures/semantic_matrix'
            matrix.mkdir(parents=True)
            spec = root / 'docs/SPEC.md'
            spec.write_text('### INIT-001 Local defaults\n')
            for name in ['valid.tnx', 'boundary.tnx']:
                (matrix / name).write_text('')
            def evidence(name):
                return dict(source=str((matrix / name).relative_to(root)),
                            exit=0, stdout='0\n', oracle='The default is zero.')
            rule = dict(id='INIT-001', positive=evidence('valid.tnx'),
                        boundary=evidence('boundary.tnx'))
            index = matrix / 'rules.json'
            index.write_text(json.dumps([rule]))
            self.assertEqual(reference.language_rules(root, '2.9.11')['rule_count'], 1)
            index.write_text(json.dumps([rule, rule]))
            with self.assertRaisesRegex(ValueError, 'duplicate language rule'):
                reference.language_rules(root, '2.9.11')
            index.write_text(json.dumps([rule]))
            spec.write_text('### INIT-002 Renamed rule\n')
            with self.assertRaisesRegex(ValueError, 'rule references differ'):
                reference.language_rules(root, '2.9.11')
            spec.write_text('### INIT-001 Local defaults\n')
            (matrix / 'boundary.tnx').unlink()
            with self.assertRaisesRegex(ValueError, 'missing or invalid fixture'):
                reference.language_rules(root, '2.9.11')

    def test_bundled_and_extended_release_manifests_resolve_their_own_sources(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            for directory, name in [('crates/tinox-core/packages', 'hex'),
                                    ('crates/tinox-core-ext', 'crypto')]:
                manifest = root / directory / name / 'tinox.toml'
                manifest.parent.mkdir(parents=True)
                manifest.write_text(f'[package]\ncompiler = \"2.9.11\"\nname = "{name}"\nversion = "1.1.0"\n')
            inventory = reference.packages(root)
            self.assertEqual({p['name'] for p in inventory}, {'hex', 'crypto'})
            sources = {p['name']: reference.package_source(root, p) for p in inventory}
            self.assertEqual(sources['hex'], root / 'crates/tinox-core/tinox/core/hex')
            self.assertEqual(sources['crypto'], root / 'crates/tinox-core-ext/crypto/tinox/core/crypto')

    def test_inventory_rejects_translation_drift_and_dangling_navigation(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            good = '<a href="#mod-a">A</a><div class="mod-section" id="mod-a"></div>'
            (root / 'docs.html').write_text(good)
            (root / 'docs_en.html').write_text(good)
            self.assertEqual(reference.check_inventories(root), ['mod-a'])
            (root / 'docs_en.html').write_text(good.replace('mod-a', 'mod-b'))
            with self.assertRaisesRegex(ValueError, 'inventories differ'):
                reference.check_inventories(root)
            (root / 'docs_en.html').write_text(good.replace('id="mod-a"', 'id="mod-b"'))
            with self.assertRaisesRegex(ValueError, 'missing anchors'):
                reference.check_inventories(root)

    def test_existing_versions_are_never_rewritten(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            page = root / 'docs/tinox-core/demo/1-0-0/docs.html'
            page.parent.mkdir(parents=True)
            content = '<p>Immutable historical explanation</p>'
            page.write_text(content)
            package = dict(docs=str(page.relative_to(root)))
            with patch.object(reference, 'run', side_effect=AssertionError('must not generate')):
                self.assertFalse(reference.stage_package(root, Path('unused'), package))
            self.assertEqual(page.read_text(), content)
            self.assertEqual(list(page.parent.iterdir()), [page])

    def test_broken_dependency_link_blocks_release(self):
        with tempfile.TemporaryDirectory() as temp:
            page = Path(temp) / 'docs.html'
            page.write_text('<a href="../../absent/1-0-0/docs.html">dependency</a>')
            with self.assertRaisesRegex(ValueError, 'broken dependency'):
                reference.check_links(page)

    def test_new_version_is_staged_with_source_metadata_once(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            manifest = root / 'crates/tinox-core-ext/demo/tinox.toml'
            manifest.parent.mkdir(parents=True)
            manifest.write_text('[package]\ncompiler = \"2.9.11\"\nname = "demo"\nversion = "1.0.1"\n')
            source = manifest.parent / 'tinox/core/demo'
            source.mkdir(parents=True)
            (source / 'Demo.tnx').write_text('class Demo {}')
            package = dict(name='demo', manifest=str(manifest.relative_to(root)),
                           docs='docs/tinox-core/demo/1-0-1/docs.html')

            def fake_run(binary, *args, cwd=None):
                if args[0] == 'doc':
                    self.assertTrue((cwd / 'src/Demo.tnx').is_file())
                    self.assertEqual((cwd / 'tinox.toml').read_text(), manifest.read_text())
                    Path(args[2]).write_text('<p>Generated API</p>')
                    return ''
                return '{"schema_version": 1, "sources": {"Demo.tnx": []}}'

            with patch.object(reference, 'run', side_effect=fake_run):
                self.assertTrue(reference.stage_package(root, Path('unused'), package))
                self.assertFalse(reference.stage_package(root, Path('unused'), package))
            self.assertTrue((root / package['docs']).is_file())
            self.assertTrue((root / package['docs']).with_name('reference.json').is_file())

    def test_invalid_coordinates_and_incomplete_versions_fail(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            with self.assertRaises(ValueError):
                reference.page_path(root, '../group', 'demo', '1.0.0')
            page = root / 'docs/tinox-core/demo/1-0-0/docs.html'
            page.parent.mkdir(parents=True)
            with self.assertRaisesRegex(ValueError, 'incomplete version'):
                reference.stage_package(root, Path('unused'), dict(docs=str(page.relative_to(root))))


if __name__ == '__main__':
    unittest.main()
