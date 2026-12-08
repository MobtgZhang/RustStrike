(module
  (func (export "ruststrike_rule_v1") (param $rule i32) (param $base i32) (result i32)
    local.get $rule
    i32.const 3
    i32.eq
    if (result i32)
      i32.const 2
    else
      local.get $base
    end))
