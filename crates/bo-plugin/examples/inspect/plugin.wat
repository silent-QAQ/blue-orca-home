(module
  (import "bo" "host_query" (func $query (param i32 i32 i32 i32) (result i32)))
  (memory (export "memory") 1 1)
  ;; Pass the user's query name directly to the read-only host dispatcher.
  (func (export "run") (param $tool i32) (param $len i32) (result i32)
    i32.const 32768 local.get $len i32.const 0 i32.const 16384 call $query))
