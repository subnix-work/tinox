// Fixed open-loop schedule. Every offered request gets a sample, including
// deadlines missed before sending. Workers never share a connection or a key.
package main

import (
	"bufio"
	"context"
	"encoding/json"
	"flag"
	"fmt"
	"io"
	"log"
	"net/http"
	"os"
	"strings"
	"sync"
	"time"
)

const workers = 16
const timeout = 250 * time.Millisecond

type sample struct {
	us   int64
	code int
}
type call struct {
	method, path, body string
	status, value      int
}

func operation(kind string, lane, n int) call {
	switch kind {
	case "json":
		return call{"POST", "/validate", `{"value":73}`, 200, 73}
	case "crud":
		path := fmt.Sprintf("/items/%d", 1025+lane+workers*(n/4))
		return call{[]string{"POST", "GET", "PUT", "DELETE"}[n%4], path, "", []int{201, 200, 200, 200}[n%4], []int{1, 1, 2, 2}[n%4]}
	case "mixed":
		// Each lane owns 64 keys, four reads then one increment on each visit.
		round := n / 5
		path := fmt.Sprintf("/items/%d", 1+lane+workers*(round%64))
		value := 1 + round/64
		if n%5 == 4 {
			return call{"PUT", path, "", 200, value + 1}
		}
		return call{"GET", path, "", 200, value}
	}
	panic(kind)
}

func send(client *http.Client, base string, op call, due time.Time) int {
	if time.Since(due) >= timeout {
		return -1
	}
	// Do not cancel a healthy connection just because this worker ran late.
	// Charge all queue delay to latency and bound each network operation separately.
	ctx, cancel := context.WithTimeout(context.Background(), timeout)
	defer cancel()
	req, err := http.NewRequestWithContext(ctx, op.method, base+op.path, strings.NewReader(op.body))
	if err != nil {
		panic(err)
	}
	req.Header.Set("Content-Type", "application/json")
	res, err := client.Do(req)
	if err != nil {
		if ctx.Err() != nil {
			return -2
		}
		return -3
	}
	body, err := io.ReadAll(res.Body)
	res.Body.Close()
	if err != nil {
		if ctx.Err() != nil {
			return -2
		}
		return -3
	}
	if res.StatusCode != op.status {
		return res.StatusCode
	}
	var payload struct{ Value int }
	if json.Unmarshal(body, &payload) != nil || payload.Value != op.value {
		return -4
	}
	return 0
}

func main() {
	base := flag.String("base", "", "service URL")
	kind := flag.String("workload", "", "json, crud or mixed")
	rate := flag.Int("rate", 0, "offered requests per second")
	seconds := flag.Int("seconds", 0, "schedule duration")
	flag.Parse()
	if *rate < 1 || *seconds < 1 || *base == "" {
		log.Fatal("invalid schedule")
	}
	samples := make([]sample, (*rate)*(*seconds))
	start := time.Now().Add(50 * time.Millisecond)
	var wg sync.WaitGroup
	for lane := 0; lane < workers; lane++ {
		wg.Add(1)
		go func() {
			defer wg.Done()
			client := &http.Client{Transport: &http.Transport{DisableCompression: true, MaxConnsPerHost: 1},
				CheckRedirect: func(*http.Request, []*http.Request) error { return http.ErrUseLastResponse }}
			defer client.CloseIdleConnections()
			for i := lane; i < len(samples); i += workers {
				due := start.Add(time.Duration(i) * time.Second / time.Duration(*rate))
				time.Sleep(time.Until(due))
				code := send(client, *base, operation(*kind, lane, i/workers), due)
				samples[i] = sample{time.Since(due).Microseconds(), code}
			}
		}()
	}
	wg.Wait()
	elapsed := max(time.Duration(*seconds)*time.Second, time.Since(start))
	out := bufio.NewWriter(os.Stdout)
	fmt.Fprintln(out, elapsed.Microseconds())
	for _, s := range samples {
		fmt.Fprintf(out, "%d,%d\n", s.us, s.code)
	}
	if err := out.Flush(); err != nil {
		log.Fatal(err)
	}
}
