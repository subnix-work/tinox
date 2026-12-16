// Service fixture for issue #707. Only the documented request domain is timed.
package main

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"log"
	"net/http"
	"strconv"

	"github.com/jackc/pgx/v5"
	"github.com/jackc/pgx/v5/pgxpool"
)

type payload struct {
	Value int64 `json:"value"`
}

func reply(w http.ResponseWriter, code int, value int64) {
	w.Header().Set("Content-Type", "application/json")
	w.WriteHeader(code)
	if code >= 400 {
		fmt.Fprint(w, "{}")
		return
	}
	fmt.Fprintf(w, `{"value":%d}`, value)
}

func validate(w http.ResponseWriter, r *http.Request) {
	var p payload
	if err := json.NewDecoder(r.Body).Decode(&p); err != nil || p.Value < 1 || p.Value > 1000 {
		reply(w, 422, 0)
		return
	}
	w.Header().Set("Content-Type", "application/json")
	json.NewEncoder(w).Encode(p)
}

func database(pool *pgxpool.Pool, sql string, success, missing int) http.HandlerFunc {
	return func(w http.ResponseWriter, r *http.Request) {
		id, err := strconv.ParseInt(r.PathValue("id"), 10, 64)
		if err != nil {
			reply(w, 400, 0)
			return
		}
		ctx := r.Context()
		tx, err := pool.Begin(ctx)
		if err != nil {
			reply(w, 500, 0)
			return
		}
		defer tx.Rollback(ctx)
		var value int64
		err = tx.QueryRow(ctx, sql, id).Scan(&value)
		if errors.Is(err, pgx.ErrNoRows) {
			successCode := missing
			if tx.Commit(ctx) != nil {
				successCode = 500
			}
			reply(w, successCode, 0)
			return
		}
		if err != nil || tx.Commit(ctx) != nil {
			reply(w, 500, 0)
			return
		}
		reply(w, success, value)
	}
}

func main() {
	ctx := context.Background()
	cfg, err := pgxpool.ParseConfig("postgres://bench:bench@pg:5432/bench?sslmode=disable")
	if err != nil {
		log.Fatal(err)
	}
	cfg.MaxConns = 8
	pool, err := pgxpool.NewWithConfig(ctx, cfg)
	if err != nil {
		log.Fatal(err)
	}
	defer pool.Close()
	mux := http.NewServeMux()
	mux.HandleFunc("POST /validate", validate)
	mux.HandleFunc("POST /items/{id}", database(pool, "INSERT INTO items VALUES ($1,1) ON CONFLICT DO NOTHING RETURNING value", 201, 409))
	mux.HandleFunc("GET /items/{id}", database(pool, "SELECT value FROM items WHERE id=$1", 200, 404))
	mux.HandleFunc("PUT /items/{id}", database(pool, "UPDATE items SET value=value+1 WHERE id=$1 RETURNING value", 200, 404))
	mux.HandleFunc("DELETE /items/{id}", database(pool, "DELETE FROM items WHERE id=$1 RETURNING value", 200, 404))
	log.Fatal(http.ListenAndServe(":8080", mux))
}
