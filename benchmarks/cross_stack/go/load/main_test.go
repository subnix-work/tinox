package main

import (
	"fmt"
	"testing"
	"time"
)

func TestStateTransitions(t *testing.T) {
	for lane := 0; lane < workers; lane++ {
		for i, method := range []string{"POST", "GET", "PUT", "DELETE"} {
			op := operation("crud", lane, i)
			if op.method != method || op.path != fmt.Sprintf("/items/%d", 1025+lane) || op.value != 1+i/2 {
				t.Fatal(lane, i, op)
			}
		}
		if operation("crud", lane, 4).path == operation("crud", lane, 0).path {
			t.Fatal("reused key")
		}
		for n := 0; n < 640; n++ {
			op := operation("mixed", lane, n)
			if (op.method == "PUT") != (n%5 == 4) || op.value != 1+n/320+(n%5+1)/5 {
				t.Fatal(lane, n, op)
			}
			if op.path != fmt.Sprintf("/items/%d", 1+lane+workers*((n/5)%64)) {
				t.Fatal(op)
			}
		}
	}
}

func TestExpiredIsCountedBeforeSend(t *testing.T) {
	if send(nil, "", call{}, time.Now().Add(-2*timeout)) != -1 {
		t.Fatal("expected expired")
	}
}
