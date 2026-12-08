use std::{fs::File, io::Read, path::Path};

use anyhow::{Context, Result, ensure};
use ruststrike_gameplay::MatchRules;
use wasmi::{Config, Engine, Linker, Module, Store, StoreLimitsBuilder};

const MAX_MODULE_BYTES: u64 = 64 * 1024;
const FUEL: u64 = 100_000;
const ENTRY_POINT: &str = "ruststrike_rule_v1";

pub fn load(path: &Path, base: MatchRules) -> Result<MatchRules> {
    let mut bytes = Vec::new();
    File::open(path)?
        .take(MAX_MODULE_BYTES + 1)
        .read_to_end(&mut bytes)?;
    evaluate(&bytes, base)
}

fn evaluate(bytes: &[u8], base: MatchRules) -> Result<MatchRules> {
    ensure!(
        bytes.len() as u64 <= MAX_MODULE_BYTES,
        "rule mod is too large"
    );
    let mut config = Config::default();
    config
        .consume_fuel(true)
        .set_max_recursion_depth(64)
        .set_min_stack_height(1024)
        .set_max_stack_height(64 * 1024);
    let engine = Engine::new(&config);
    let module = Module::new(&engine, bytes).context("invalid WebAssembly module")?;
    ensure!(
        module.imports().next().is_none(),
        "rule mod cannot import capabilities"
    );
    let limits = StoreLimitsBuilder::new()
        .instances(1)
        .memories(1)
        .memory_size(64 * 1024)
        .tables(0)
        .trap_on_grow_failure(true)
        .build();
    let mut store = Store::new(&engine, limits);
    store.limiter(|limits| limits);
    store.set_fuel(FUEL)?;
    let instance = Linker::new(&engine)
        .instantiate_and_start(&mut store, &module)
        .context("rule mod could not start within its limits")?;
    let entry = instance
        .get_typed_func::<(i32, i32), i32>(&store, ENTRY_POINT)
        .context("missing rule mod v1 entry point")?;

    let mut rule_value = |rule, value| {
        entry
            .call(&mut store, (rule, value))
            .with_context(|| format!("rule mod failed while evaluating rule {rule}"))
    };
    let rules = MatchRules {
        warmup_ticks: u64::try_from(rule_value(0, base.warmup_ticks.try_into()?)?)?,
        round_ticks: u64::try_from(rule_value(1, base.round_ticks.try_into()?)?)?,
        between_ticks: u64::try_from(rule_value(2, base.between_ticks.try_into()?)?)?,
        score_limit: u8::try_from(rule_value(3, base.score_limit.into())?)?,
        ..base
    };
    ensure!(rules.is_valid(), "rule mod returned invalid match rules");
    Ok(rules)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sample_mod_changes_the_score_limit_only() {
        let module = wat::parse_str(include_str!("../../../assets/mods/short-match.wat")).unwrap();
        let base = MatchRules::default();
        let rules = evaluate(&module, base).unwrap();
        assert_eq!(
            rules,
            MatchRules {
                score_limit: 2,
                ..base
            }
        );
    }

    #[test]
    fn faults_and_invalid_results_are_rejected() {
        for source in [
            r#"(module (import "host" "access" (func)))"#,
            r#"(module (memory 2))"#,
            r#"(module (table 1 funcref))"#,
            r#"(module (func $start (loop $again br $again)) (start $start))"#,
            r#"(module (func (export "ruststrike_rule_v1") (param i32 i32) (result i32) (loop $again br $again) i32.const 1))"#,
            r#"(module (memory 1) (func (export "ruststrike_rule_v1") (param i32 i32) (result i32) i32.const 1 memory.grow))"#,
            r#"(module (func (export "ruststrike_rule_v1") (param i32 i32) (result i32) unreachable))"#,
            r#"(module (func (export "ruststrike_rule_v1") (param i32 i32) (result i32) i32.const 0))"#,
        ] {
            let module = wat::parse_str(source).unwrap();
            assert!(
                evaluate(&module, MatchRules::default()).is_err(),
                "accepted {source}"
            );
        }
    }
}
