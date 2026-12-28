//! CEL Policy YAML is a rule language over CEL expressions. Compile all
//! branches, including unreachable ones, before publishing any of them.
use std::collections::HashSet;
use std::sync::{
    OnceLock,
    atomic::{AtomicBool, AtomicUsize, Ordering},
};

use anyhow::{Context, Result, bail, ensure};
use cel_core::{
    Activation, Ast, BinaryOp, CelType, Env, Expr, MapActivation, Program, SpannedExpr, Value,
    parser::{ParseOptions, parse_with_options},
};
use serde::{Deserialize, Deserializer};
use serde_json::Value as Json;

use super::{Check, Format, Outcome, Reason};

const STATIC_LIMIT: usize = 512;
pub(super) const RUNTIME_LIMIT: usize = 4096;

// serde_yaml normally coerces YAML scalars into strings. In CEL Policy,
// booleans and arrays cannot substitute for an expression source string.
struct Source(String);

impl<'de> Deserialize<'de> for Source {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        match serde_yaml::Value::deserialize(deserializer)? {
            serde_yaml::Value::String(s) => Ok(Self(s)),
            _ => Err(serde::de::Error::custom("expected CEL expression string")),
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Document {
    name: String,
    rule: Rule,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Rule {
    #[serde(default)]
    variables: Vec<Variable>,
    #[serde(rename = "match")]
    branches: Vec<Branch>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Variable {
    name: String,
    expression: Source,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Branch {
    condition: Option<Source>,
    output: Option<Source>,
    rule: Option<Rule>,
}

struct Expression {
    program: Program,
    cost: usize,
}

struct Block {
    variables: Vec<(String, Expression)>,
    branches: Vec<(Option<Expression>, ResultExpr)>,
}

enum ResultExpr {
    Output(Expression),
    Nested(Block),
}

pub(super) struct Cel {
    name: String,
    block: Block,
}

// Pin the v1 function set and count every expression node. Exclude loops,
// dynamic functions and concatenation so lazy bindings cannot amplify a
// bounded input into an unbounded computation or allocation.
fn charge(expr: &SpannedExpr, remaining: &mut usize, depth: usize) -> Result<()> {
    ensure!(depth < 32 && *remaining > 0, "CEL static budget exceeded");
    *remaining -= 1;
    let mut child = |e| charge(e, remaining, depth + 1);
    match &expr.node {
        Expr::Bool(_) | Expr::Int(_) | Expr::String(_) | Expr::Ident(_) => (),
        Expr::Member {
            expr,
            optional: false,
            ..
        }
        | Expr::Unary { expr, .. } => child(expr)?,
        Expr::Binary { left, right, op } if *op != BinaryOp::Add => {
            child(left)?;
            child(right)?;
        }
        Expr::Ternary {
            cond,
            then_expr,
            else_expr,
        } => {
            child(cond)?;
            child(then_expr)?;
            child(else_expr)?;
        }
        Expr::List(items) => {
            for item in items {
                ensure!(!item.optional, "optional CEL elements are unsupported");
                child(&item.expr)?;
            }
        }
        Expr::Call { expr, args } => {
            match &expr.node {
                Expr::Ident(name) if name == "size" => (),
                Expr::Member {
                    expr: receiver,
                    field,
                    optional: false,
                } if matches!(
                    field.as_str(),
                    "size" | "startsWith" | "endsWith" | "contains"
                ) =>
                {
                    child(receiver)?
                }
                _ => bail!("unsupported CEL function"),
            }
            for arg in args {
                child(arg)?;
            }
        }
        _ => bail!("unsupported CEL expression"),
    }
    Ok(())
}

impl Expression {
    fn compile(env: &Env, source: Source, remaining: &mut usize, decision: bool) -> Result<Self> {
        // Bound recursion before parsing, then check our language subset
        // before invoking the native checker on the unexpanded expression.
        ensure!(
            source.0.len() <= 1024
                && source.0.matches(['(', '[', '{', '!', '-', '?']).count() <= 48,
            "CEL expression too large"
        );
        let tree = parse_with_options(&source.0, ParseOptions::without_macros())
            .into_result()
            .map_err(|errors| anyhow::anyhow!("invalid CEL source: {:?}", errors.first()))?;
        let before = *remaining;
        charge(&tree, remaining, 0)?;
        let checked = env.check(&tree);
        ensure!(
            checked.errors.is_empty(),
            "CEL type error: {:?}",
            checked.errors.first()
        );
        let ast = Ast::new_checked(tree, source.0, checked);
        if decision {
            ensure!(
                ast.result_type() == Some(&CelType::Bool),
                "CEL condition or output must be bool"
            );
        }
        Ok(Self {
            program: env.program(&ast)?,
            cost: before - *remaining,
        })
    }

    fn eval(&self, activation: &dyn Activation, budget: &Budget) -> Option<Value> {
        // Debit once for the entire expression, even if CEL short-circuits.
        // Charge for comparisons and set scans using the actual input size.
        let cost = self.cost * budget.input_weight;
        if budget
            .remaining
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |b| {
                b.checked_sub(cost)
            })
            .is_err()
        {
            // Cost exhaustion cannot be masked by a later true disjunct.
            budget.exhausted.store(true, Ordering::Relaxed);
            return None;
        }
        Some(self.program.eval(activation))
    }

    fn boolean(&self, activation: &dyn Activation, budget: &Budget) -> Result<bool> {
        match self.eval(activation, budget) {
            Some(Value::Bool(value)) => Ok(value),
            _ => bail!("CEL evaluation failed"),
        }
    }
}

struct Budget {
    remaining: AtomicUsize,
    exhausted: AtomicBool,
    input_weight: usize,
}

// Each declaration closes over only the preceding bindings. The initializer
// is evaluated at most once and only when that name is actually selected.
struct Binding<'a> {
    name: &'a str,
    expression: &'a Expression,
    value: OnceLock<Option<Value>>,
    outer: &'a dyn Activation,
    budget: &'a Budget,
}

impl Activation for Binding<'_> {
    fn resolve(&self, name: &str) -> Option<Value> {
        if name == self.name {
            self.value
                .get_or_init(|| self.expression.eval(self.outer, self.budget))
                .clone()
        } else {
            self.outer.resolve(name)
        }
    }
}

impl Block {
    fn compile(rule: Rule, mut env: Env, remaining: &mut usize, depth: usize) -> Result<Self> {
        ensure!(
            depth < 8 && rule.variables.len() <= 16,
            "CEL rule nesting or variable limit"
        );
        let mut variables = Vec::new();
        let mut names = HashSet::new();
        for variable in rule.variables {
            ensure!(
                variable
                    .name
                    .starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
                    && variable
                        .name
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'_')
                    && names.insert(variable.name.clone()),
                "invalid or duplicate variable name"
            );
            let name = format!("variables.{}", variable.name);
            let value = Expression::compile(&env, variable.expression, remaining, false)?;
            env.add_variable(
                &name,
                value
                    .program
                    .ast()
                    .result_type()
                    .context("untyped variable")?
                    .clone(),
            );
            variables.push((name, value));
        }
        let end = rule.branches.len();
        ensure!(end > 0, "empty CEL rule");
        let mut branches = Vec::new();
        for (i, branch) in rule.branches.into_iter().enumerate() {
            ensure!(
                branch.condition.is_none() == (i + 1 == end),
                "require exactly one final unconditional CEL match"
            );
            let condition = branch
                .condition
                .map(|s| Expression::compile(&env, s, remaining, true))
                .transpose()?;
            let result = match (branch.output, branch.rule) {
                (Some(source), None) => {
                    ResultExpr::Output(Expression::compile(&env, source, remaining, true)?)
                }
                (None, Some(child)) => {
                    ResultExpr::Nested(Self::compile(child, env.clone(), remaining, depth + 1)?)
                }
                _ => bail!("choose exactly one CEL output or nested rule"),
            };
            branches.push((condition, result));
        }
        Ok(Self {
            variables,
            branches,
        })
    }

    fn run(
        &self,
        outer: &dyn Activation,
        budget: &Budget,
        index: usize,
        path: &mut String,
    ) -> Result<bool> {
        if let Some((name, expression)) = self.variables.get(index) {
            let binding = Binding {
                name,
                expression,
                value: OnceLock::new(),
                outer,
                budget,
            };
            return self.run(&binding, budget, index + 1, path);
        }
        for (i, (condition, result)) in self.branches.iter().enumerate() {
            if let Some(condition) = condition
                && !condition.boolean(outer, budget)?
            {
                continue;
            }
            path.push_str(&format!("/{i}"));
            return match result {
                ResultExpr::Output(output) => output.boolean(outer, budget),
                ResultExpr::Nested(block) => block.run(outer, budget, 0, path),
            };
        }
        bail!("no CEL decision")
    }
}

// Qualified names are declared to the CEL type checker individually.
// Unlike map<string,dyn> this rejects unknown fields even on a dead branch.
const STRINGS: &[&str] = &[
    "principal.type",
    "principal.id",
    "action",
    "resource.type",
    "resource.id",
    "resource.order",
    "resource.warehouse",
    "context.tenant",
    "context.check",
    "context.caller",
    "context.initiator",
    "context.actingFor.type",
    "context.actingFor.id",
    "context.workload",
    "context.arguments.sku",
];
const INTEGERS: &[&str] = &["resource.revision", "context.arguments.quantity"];

impl Cel {
    pub fn compile(check: Check, format: Format, source: &str) -> Result<Self> {
        let doc = match format {
            Format::CelPolicyYaml => {
                serde_yaml::from_str::<Document>(source).context("CEL Policy YAML")?
            }
            Format::CelExpression => Document {
                name: check.name().to_owned(),
                rule: Rule {
                    variables: Vec::new(),
                    branches: vec![Branch {
                        condition: None,
                        output: Some(Source(source.to_owned())),
                        rule: None,
                    }],
                },
            },
            _ => bail!("incompatible CEL format"),
        };
        ensure!(
            !doc.name.trim().is_empty() && doc.name.len() <= 128,
            "invalid CEL policy name"
        );
        let mut env = Env::with_standard_library();
        for &key in STRINGS {
            env.add_variable(key, CelType::String);
        }
        for &key in INTEGERS {
            env.add_variable(key, CelType::Int);
        }
        env.add_variable(
            format!("principal.{}", check.collection()),
            CelType::list(CelType::String),
        );
        let mut remaining = STATIC_LIMIT;
        Ok(Self {
            name: doc.name,
            block: Block::compile(doc.rule, env, &mut remaining, 0)?,
        })
    }

    pub fn evaluate(&self, input: &Json, check: Check, limit: usize) -> Result<Outcome> {
        let value = |key: &str| key.split('.').fold(input, |v, field| &v[field]);
        let mut vars = MapActivation::new();
        let mut bytes = 0;
        for &key in STRINGS {
            let s = value(key).as_str().context("missing string")?;
            vars.insert(key, s);
            bytes += s.len();
        }
        for &key in INTEGERS {
            vars.insert(key, value(key).as_i64().context("missing integer")?);
        }
        let key = format!("principal.{}", check.collection());
        let items = value(&key).as_array().context("missing collection")?;
        let mut list = Vec::new();
        for item in items {
            let s = item.as_str().context("missing item")?;
            bytes += s.len();
            list.push(s);
        }
        vars.insert(key, Value::list(list));
        let budget = Budget {
            remaining: AtomicUsize::new(limit),
            exhausted: AtomicBool::new(false),
            input_weight: 1 + bytes / 128 + items.len(),
        };
        let mut path = self.name.clone();
        let allow = self.block.run(&vars, &budget, 0, &mut path)?;
        ensure!(
            !budget.exhausted.load(Ordering::Relaxed),
            "CEL runtime budget exceeded"
        );
        Ok(Outcome {
            reason: if allow {
                Reason::Granted
            } else {
                check.refusal()
            },
            rules: vec![path],
        })
    }
}
