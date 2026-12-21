(module
  (import "bo" "kv_set" (func (param i32 i32 i32 i32) (result i32)))
  (import "bo" "kv_get" (func (param i32 i32 i32 i32) (result i32)))
  (import "bo" "config_get" (func (param i32 i32 i32 i32) (result i32)))
  (memory (export "memory") 1 1)
  (data (i32.const 16384) "lastprefix")
  (func (export "run") (param i32 i32) (result i32) (local i32)
    local.get 0
    if
      i32.const 16384 i32.const 4 i32.const 0 i32.const 16384 call 1 return
    end
    i32.const 16384 i32.const 4 i32.const 32768 local.get 1 call 0 drop
    i32.const 16388 i32.const 6 i32.const 0 i32.const 512 call 2 local.set 2
    local.get 2 i32.const 32768 local.get 1 memory.copy
    local.get 2 local.get 1 i32.add))
