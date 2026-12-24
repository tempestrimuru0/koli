# heap

A priority queue of `(key, value)` pairs, both `i64`. It is the counterpart of Rust's `std::collections::BinaryHeap`, with one difference: **the smallest key comes out first**.

The value is usually an index into your own arrays (a node, a task, an event).

## Types and functions

```
struct Heap  { keys: [i64], values: [i64] }
struct Entry { key: i64, value: i64 }

new() -> Heap                             empty heap
from(keys: [i64], values: [i64]) -> Heap  built in O(n), the arrays are copied; panics if the lengths differ
add(h: mut Heap, key: i64, value: i64)    O(log n)
take(h: mut Heap) -> Entry?               removes the smallest key; none if empty; O(log n)
peek(h: Heap) -> Entry?                   smallest key, not removed; none if empty; O(1)
size(h: Heap) -> i64                      number of entries
clear(h: mut Heap)                        removes every entry
```

**Entries with equal keys come out in no guaranteed order.** Do not rely on insertion order.

Change a heap only through these functions: writing into `h.keys` yourself breaks the order.

## Largest key first

Add the negated key, and negate it again when you take it.

```koli
use heap

fn main() {
    var h = heap.from([-3, -9, -5], [0, 1, 2])
    heap.add(mut h, -7, 3)
    while let e = heap.take(mut h) {
        print(-e.key, " ", e.value)
    }
}
```

```output
9 1
7 3
5 2
3 0
```

The smallest `i64` cannot be negated (the program stops with an overflow error). If your keys can be that small, use `-1 - key` both ways: it reverses the order and never overflows.

## Example: Dijkstra

A heap has no "decrease key": add the node again with its new distance, and skip the old entry when it comes out.

```koli
use heap

struct Edge {
    to: i64,
    cost: i64,
}

// Shortest distances from `start`; `prev` receives the node before each one on its path.
fn dijkstra(graph: [[Edge]], start: i64, prev: mut [i64]) -> [i64] {
    var dist = array(len(graph), -1)
    dist[start] = 0
    var queue = heap.new()
    heap.add(mut queue, 0, start)
    while let e = heap.take(mut queue) {
        let u = e.value
        if e.key > dist[u] { continue }
        for edge in graph[u] {
            let d = e.key + edge.cost
            if dist[edge.to] == -1 or d < dist[edge.to] {
                dist[edge.to] = d
                prev[edge.to] = u
                heap.add(mut queue, d, edge.to)
            }
        }
    }
    return dist
}

fn link(graph: mut [[Edge]], a: i64, b: i64, cost: i64) {
    push(mut graph[a], Edge(to: b, cost: cost))
}

fn main() {
    var graph: [[Edge]] = []
    for i in 0..6 {
        push(mut graph, [])
    }
    link(mut graph, 0, 1, 4)
    link(mut graph, 0, 2, 1)
    link(mut graph, 2, 1, 2)
    link(mut graph, 1, 3, 1)
    link(mut graph, 2, 3, 5)
    link(mut graph, 3, 4, 3)
    var prev = array(len(graph), -1)
    let dist = dijkstra(graph, 0, mut prev)
    for node, d in dist {
        if d == -1 {
            print(node, ": unreachable")
        } else {
            print(node, ": ", d)
        }
    }
    var path = "4"
    var at = 4
    while prev[at] != -1 {
        at = prev[at]
        path = to_str(at) + " " + path
    }
    print("path: ", path)
}
```

```output
0: 0
1: 3
2: 1
3: 4
4: 7
5: unreachable
path: 0 2 1 3 4
```
