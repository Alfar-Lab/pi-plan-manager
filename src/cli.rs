use serde::Deserialize;
use std::{collections::HashMap, sync::LazyLock};

#[derive(Deserialize)]
struct Operation {
    name: &'static str,
    usage: &'static str,
    options: Vec<&'static str>,
    required: Vec<&'static str>,
}

static OPERATIONS: LazyLock<Vec<Operation>> = LazyLock::new(|| {
    serde_json::from_str(include_str!("../operations.json")).expect("valid operation registry")
});

pub(crate) struct Options<'a>(HashMap<&'a str, &'a str>);

impl Options<'_> {
    pub(crate) fn get(&self, key: &str) -> &str {
        self.0.get(key).copied().unwrap_or_default()
    }

    pub(crate) fn has(&self, key: &str) -> bool {
        self.0.contains_key(key)
    }
}

pub(crate) fn usage() -> String {
    let lines = OPERATIONS
        .iter()
        .map(|op| op.usage)
        .collect::<Vec<_>>()
        .join("\n");
    format!("Usage:\n{lines}\n\nCompatibility: plan_init remains an alias for init --plan.")
}

pub(crate) fn parse(args: &[String]) -> Result<(&str, Options<'_>), String> {
    let op = OPERATIONS
        .iter()
        .find(|op| args.first().is_some_and(|arg| arg == op.name))
        .ok_or_else(|| format!("unknown or missing operation\n{}", usage()))?;
    let fail = |error| format!("{error}\nUsage: {}", op.usage);
    let mut result = HashMap::new();
    let mut rest = args[1..].iter();
    while let Some(token) = rest.next() {
        let name = token
            .strip_prefix("--")
            .ok_or_else(|| fail(format!("unexpected argument: {token}")))?;
        if !op.options.contains(&name) {
            return Err(fail(format!("unknown option: {token}")));
        }
        if result.contains_key(name) {
            return Err(fail(format!("duplicate option: {token}")));
        }
        let value = if matches!(name, "dry-run" | "force" | "replace" | "strict") {
            "true"
        } else {
            rest.next()
                .filter(|value| name == "progress-text" || !value.starts_with("--"))
                .ok_or_else(|| fail(format!("missing value for {token}")))?
        };
        result.insert(name, value);
    }
    let options = Options(result);
    for name in &op.required {
        if options.get(name).is_empty() {
            return Err(fail(format!("missing --{name}")));
        }
    }
    Ok((op.name, options))
}
