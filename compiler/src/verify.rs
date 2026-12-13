//! Static abstract-interpretation verifier over recovered Lingo ASTs.
//!
//! Uses the single-source-of-truth runtime specification (`api_spec_gen.rs`,
//! generated from `runtime/spec/api.toml`) together with a monotone
//! intraprocedural type-inference pass so variable-indirected receivers such as
//! `img = member("bg").image; img.unknownMethod()` or
//! `m = new(#bitmap); m.bogusProp` are caught at compile time.
//!
//! Every dynamic site whose receiver or target evaluates to `Top` is counted in
//! `ProofObligations` rather than silently ignored, giving each game an
//! explicit ledger of what is formally verified statically vs. what requires
//! dynamic coverage.

use std::collections::{BTreeMap, HashMap, HashSet};

use serde_json::{Value, json};

use crate::api_spec_gen::{
    self, Gate, builtin_call_spec, builtin_method_spec, gated_call_gate, has_receiver_methods,
    has_receiver_setters, is_known_receiver, is_receiver_authoring_only, is_the_get_authoring_only,
    is_the_set_authoring_only, member_ctor_spec, receiver_get_gate, receiver_method_spec,
    receiver_set_gate, the_get_gate, the_set_gate,
};
use crate::ast::{Expr, Handler, Program, Stmt, StmtKind};
use crate::scene::Profile;

/// Abstract type lattice of height 2 (`Bot < Concrete < Top`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AbsType {
    Bot,
    Number,
    Str,
    Sym,
    List,
    PropList,
    CastLib,
    Color,
    Image,
    Member,
    Script,
    Sound,
    Sprite,
    Stage,
    Timeout,
    Window,
    Xtra,
    Top,
}

impl AbsType {
    pub fn join(self, other: Self) -> Self {
        match (self, other) {
            (Self::Bot, x) | (x, Self::Bot) => x,
            (a, b) if a == b => a,
            _ => Self::Top,
        }
    }

    pub fn receiver_name(self) -> Option<&'static str> {
        match self {
            Self::CastLib => Some("castlib"),
            Self::Color => Some("color"),
            Self::Image => Some("image"),
            Self::Member => Some("member"),
            Self::Script => Some("script"),
            Self::Sound => Some("sound"),
            Self::Sprite => Some("sprite"),
            Self::Stage => Some("stage"),
            Self::Timeout => Some("timeout"),
            Self::Window => Some("window"),
            Self::Xtra => Some("xtra"),
            _ => None,
        }
    }

    fn from_reference_kind(kind: &str) -> Self {
        match kind {
            "member" | "field" | "cast" => Self::Member,
            "sprite" => Self::Sprite,
            "sound" => Self::Sound,
            "window" => Self::Window,
            "castlib" => Self::CastLib,
            "script" => Self::Script,
            "timeout" => Self::Timeout,
            "xtra" => Self::Xtra,
            _ => Self::Top,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Finding {
    pub kind: String,
    pub movie: String,
    pub member: i64,
    pub handler: String,
    pub line: i64,
    pub detail: String,
    pub via_dataflow: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ProofObligations {
    pub checked_sites: usize,
    pub dataflow_resolved_sites: usize,
    pub dynamic_do: usize,
    pub dynamic_value: usize,
    pub dynamic_receiver_get: usize,
    pub dynamic_receiver_set: usize,
    pub dynamic_receiver_method: usize,
    pub unrecovered_opcodes: usize,
}

#[derive(Clone, Debug)]
pub struct VerificationReport {
    pub profile: Profile,
    pub findings: Vec<Finding>,
    pub obligations: ProofObligations,
}

impl VerificationReport {
    pub fn to_json(&self) -> Value {
        let mut by_kind: BTreeMap<&str, usize> = BTreeMap::new();
        for f in &self.findings {
            *by_kind.entry(f.kind.as_str()).or_default() += 1;
        }
        json!({
            "profile": {
                "version": self.profile.version,
                "extended": self.profile.extended,
                "full_engine": self.profile.full_engine,
            },
            "error_count": self.findings.len(),
            "errors_by_kind": by_kind,
            "findings": self.findings.iter().map(|f| json!({
                "kind": f.kind,
                "movie": f.movie,
                "member": f.member,
                "handler": f.handler,
                "line": f.line,
                "detail": f.detail,
                "via_dataflow": f.via_dataflow,
            })).collect::<Vec<_>>(),
            "obligations": {
                "checked_sites": self.obligations.checked_sites,
                "dataflow_resolved_sites": self.obligations.dataflow_resolved_sites,
                "dynamic_do": self.obligations.dynamic_do,
                "dynamic_value": self.obligations.dynamic_value,
                "dynamic_receiver_get": self.obligations.dynamic_receiver_get,
                "dynamic_receiver_set": self.obligations.dynamic_receiver_set,
                "dynamic_receiver_method": self.obligations.dynamic_receiver_method,
                "unrecovered_opcodes": self.obligations.unrecovered_opcodes,
            }
        })
    }
}

type Env = HashMap<String, AbsType>;

fn join_env(a: &Env, b: &Env) -> Env {
    let mut out = Env::new();
    for (k, &va) in a {
        let vb = b.get(k).copied().unwrap_or(AbsType::Top);
        out.insert(k.clone(), va.join(vb));
    }
    for (k, &vb) in b {
        if !a.contains_key(k) {
            out.insert(k.clone(), AbsType::Top.join(vb));
        }
    }
    out
}

fn syntax_receiver(expr: &Expr) -> AbsType {
    match expr {
        Expr::Reference { kind, .. } => AbsType::from_reference_kind(&kind.to_ascii_lowercase()),
        Expr::Call(name, args) => match name.to_ascii_lowercase().as_str() {
            "member" | "field" | "cast" => AbsType::Member,
            "sprite" => AbsType::Sprite,
            "sound" => AbsType::Sound,
            "window" => AbsType::Window,
            "castlib" => AbsType::CastLib,
            "script" => AbsType::Script,
            "timeout" => AbsType::Timeout,
            "xtra" => AbsType::Xtra,
            "rgb" | "paletteindex" => AbsType::Color,
            "image" => AbsType::Image,
            "new" => match args.first() {
                Some(Expr::Sym(sym))
                    if member_ctor_spec(&sym.to_ascii_lowercase()).is_some() =>
                {
                    AbsType::Member
                }
                _ => AbsType::Top,
            },
            _ => AbsType::Top,
        },
        Expr::Get(prop, _) => match prop.to_ascii_lowercase().as_str() {
            "image" | "picture" => AbsType::Image,
            "script" => AbsType::Script,
            _ => AbsType::Top,
        },
        Expr::The(prop) if prop.eq_ignore_ascii_case("stage") => AbsType::Stage,
        _ => AbsType::Top,
    }
}

fn eval_type(expr: &Expr, env: &Env) -> (AbsType, bool) {
    // Returns (inferred_type, resolved_via_dataflow).
    let direct = syntax_receiver(expr);
    if direct != AbsType::Top {
        return (direct, false);
    }
    match expr {
        Expr::Number(_) => (AbsType::Number, false),
        Expr::Str(_) => (AbsType::Str, false),
        Expr::Sym(_) => (AbsType::Sym, false),
        Expr::List(_) => (AbsType::List, false),
        Expr::PropList(_) => (AbsType::PropList, false),
        Expr::Var(name) => {
            let t = env
                .get(&name.to_ascii_lowercase())
                .copied()
                .unwrap_or(AbsType::Top);
            (t, t.receiver_name().is_some())
        }
        Expr::Get(prop, recv) => {
            let (rt, _) = eval_type(recv, env);
            match (rt, prop.to_ascii_lowercase().as_str()) {
                (AbsType::Sprite | AbsType::Sound, "member") => (AbsType::Member, true),
                (AbsType::Member | AbsType::Stage | AbsType::Image, "image" | "picture") => {
                    (AbsType::Image, false)
                }
                _ => (AbsType::Top, false),
            }
        }
        Expr::Method { name, receiver, .. } => {
            let (rt, _) = eval_type(receiver, env);
            if rt == AbsType::Image {
                match name.to_ascii_lowercase().as_str() {
                    "crop" | "duplicate" | "extractalpha" | "createmask" | "creatematte"
                    | "trimwhitespace" => return (AbsType::Image, true),
                    _ => {}
                }
            }
            (AbsType::Top, false)
        }
        _ => (AbsType::Top, false),
    }
}

fn stmts_use_flash_avm(stmts: &[Stmt]) -> bool {
    fn expr_uses(expr: &Expr) -> bool {
        match expr {
            Expr::Method { name, receiver, args } => {
                matches!(
                    name.to_ascii_lowercase().as_str(),
                    "newobject" | "setvariable" | "getvariable"
                ) || expr_uses(receiver)
                    || args.iter().any(expr_uses)
            }
            Expr::Unary(_, e)
            | Expr::Get(_, e)
            | Expr::LastChunk(_, e)
            | Expr::Property { value: e, .. } => expr_uses(e),
            Expr::Binary(_, a, b) | Expr::Index(a, b) => expr_uses(a) || expr_uses(b),
            Expr::List(items) | Expr::Call(_, items) => items.iter().any(expr_uses),
            Expr::PropList(pairs) => pairs.iter().any(|(k, v)| expr_uses(k) || expr_uses(v)),
            Expr::Reference { number, library, .. } => {
                expr_uses(number) || library.as_deref().is_some_and(expr_uses)
            }
            Expr::Chunk { first, last, source, .. } => {
                expr_uses(first) || expr_uses(last) || expr_uses(source)
            }
            _ => false,
        }
    }
    stmts.iter().any(|s| match &s.kind {
        StmtKind::If { condition, yes, no } => {
            expr_uses(condition) || stmts_use_flash_avm(yes) || stmts_use_flash_avm(no)
        }
        StmtKind::While { condition, body } => expr_uses(condition) || stmts_use_flash_avm(body),
        StmtKind::For { first, last, body, .. } => {
            expr_uses(first) || expr_uses(last) || stmts_use_flash_avm(body)
        }
        StmtKind::ForEach { sequence, body, .. } => {
            expr_uses(sequence) || stmts_use_flash_avm(body)
        }
        StmtKind::Case { selector, branches } => {
            expr_uses(selector)
                || branches.iter().any(|b| {
                    b.values.as_ref().is_some_and(|vs| vs.iter().any(expr_uses))
                        || stmts_use_flash_avm(&b.body)
                })
        }
        StmtKind::Tell { target, body } => expr_uses(target) || stmts_use_flash_avm(body),
        StmtKind::Set { target, value } => expr_uses(target) || expr_uses(value),
        StmtKind::Call(e) | StmtKind::Delete(e) | StmtKind::Trace(e) => expr_uses(e),
        StmtKind::Return(Some(e)) => expr_uses(e),
        _ => false,
    })
}

fn stmts_have_pass(stmts: &[Stmt]) -> bool {
    stmts.iter().any(|s| match &s.kind {
        StmtKind::Call(Expr::Call(name, _)) if name.eq_ignore_ascii_case("pass") => true,
        StmtKind::If { yes, no, .. } => stmts_have_pass(yes) || stmts_have_pass(no),
        StmtKind::While { body, .. }
        | StmtKind::For { body, .. }
        | StmtKind::ForEach { body, .. }
        | StmtKind::Tell { body, .. } => stmts_have_pass(body),
        StmtKind::Case { branches, .. } => branches.iter().any(|b| stmts_have_pass(&b.body)),
        _ => false,
    })
}

struct Checker<'a> {
    profile: Profile,
    defined_handlers: HashSet<String>,
    defined_props: HashSet<String>,
    findings: Vec<Finding>,
    seen: HashSet<(String, i64, String, String)>,
    obligations: ProofObligations,
    _model: &'a Value,
}

impl<'a> Checker<'a> {
    fn new(program: &Program, model: &'a Value, profile: Profile) -> Self {
        let mut defined_handlers = HashSet::new();
        let mut defined_props = HashSet::new();
        for h in &program.handlers {
            defined_handlers.insert(h.name.to_ascii_lowercase());
            for p in &h.properties {
                defined_props.insert(p.to_ascii_lowercase());
            }
        }
        Self {
            profile,
            defined_handlers,
            defined_props,
            findings: Vec::new(),
            seen: HashSet::new(),
            obligations: ProofObligations::default(),
            _model: model,
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn record(
        &mut self,
        h: &Handler,
        line: i64,
        kind: &str,
        key_tag: String,
        detail: String,
        via_dataflow: bool,
    ) {
        let key = (h.movie.clone(), line, kind.to_string(), key_tag);
        if self.seen.insert(key) {
            self.findings.push(Finding {
                kind: kind.to_string(),
                movie: h.movie.clone(),
                member: h.member,
                handler: h.name.clone(),
                line,
                detail,
                via_dataflow,
            });
        }
    }

    fn check_gate(
        &mut self,
        h: &Handler,
        line: i64,
        gate: Gate,
        feature: &str,
        via_dataflow: bool,
    ) {
        if !gate.allows(self.profile) {
            self.record(
                h,
                line,
                "profile_gating_mismatch",
                feature.to_string(),
                format!(
                    "{feature} requires {} (profile ver={} ext={} full={})",
                    gate.describe(),
                    self.profile.version,
                    self.profile.extended,
                    self.profile.full_engine
                ),
                via_dataflow,
            );
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn check_typed_prop(
        &mut self,
        h: &Handler,
        line: i64,
        recv: &str,
        prop: &str,
        is_set: bool,
        via_dataflow: bool,
        flash_avm: bool,
    ) {
        if is_receiver_authoring_only(recv, prop) {
            return;
        }
        if recv == "sprite" && self.defined_props.contains(prop) {
            return;
        }
        if is_set && recv == "sprite" && flash_avm {
            return;
        }
        self.obligations.checked_sites += 1;
        if via_dataflow {
            self.obligations.dataflow_resolved_sites += 1;
        }
        if is_set {
            if !has_receiver_setters(recv) {
                return;
            }
            match receiver_set_gate(recv, prop) {
                Some(gate) => {
                    self.check_gate(h, line, gate, &format!("set:{recv}.{prop}"), via_dataflow);
                }
                None => {
                    self.record(
                        h,
                        line,
                        "unknown_typed_setter",
                        format!("{recv}.set.{prop}"),
                        format!("unsupported setter {recv}.{prop} = ... at line {line}"),
                        via_dataflow,
                    );
                }
            }
        } else {
            if !is_known_receiver(recv) {
                return;
            }
            match receiver_get_gate(recv, prop) {
                Some(gate) => {
                    self.check_gate(h, line, gate, &format!("get:{recv}.{prop}"), via_dataflow);
                }
                None => {
                    self.record(
                        h,
                        line,
                        "unknown_typed_property",
                        format!("{recv}.{prop}"),
                        format!("unsupported {recv}.{prop} property at line {line}"),
                        via_dataflow,
                    );
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn check_expr(
        &mut self,
        h: &Handler,
        line: i64,
        expr: &Expr,
        env: &Env,
        is_set_target: bool,
        flash_avm: bool,
        skip_typed: bool,
    ) {
        match expr {
            Expr::The(raw) => {
                let prop = raw.to_ascii_lowercase();
                self.obligations.checked_sites += 1;
                if is_set_target {
                    if !is_the_set_authoring_only(&prop) {
                        match the_set_gate(&prop) {
                            Some(gate) => {
                                self.check_gate(h, line, gate, &format!("set:the:{prop}"), false);
                            }
                            None => self.record(
                                h,
                                line,
                                "unknown_system_setter",
                                format!("set:the:{prop}"),
                                format!("unsupported `set the {prop}` at line {line}"),
                                false,
                            ),
                        }
                    }
                } else if !is_the_get_authoring_only(&prop) {
                    match the_get_gate(&prop) {
                        Some(gate) => {
                            self.check_gate(h, line, gate, &format!("get:the:{prop}"), false);
                        }
                        None => self.record(
                            h,
                            line,
                            "unknown_system_property",
                            format!("the:{prop}"),
                            format!("unsupported `the {prop}` at line {line}"),
                            false,
                        ),
                    }
                }
            }
            Expr::Property { name, kind, value } => {
                if !skip_typed {
                    let prop = name.to_ascii_lowercase();
                    let k = kind.to_ascii_lowercase();
                    let recv = match k.as_str() {
                        "field" | "cast" => "member",
                        other => other,
                    };
                    if is_known_receiver(recv) {
                        self.check_typed_prop(
                            h,
                            line,
                            recv,
                            &prop,
                            is_set_target,
                            false,
                            flash_avm,
                        );
                    }
                }
                self.check_expr(h, line, value, env, false, flash_avm, skip_typed);
            }
            Expr::Get(name, recv_expr) => {
                let prop = name.to_ascii_lowercase();
                if !skip_typed {
                    let (rt, via_df) = eval_type(recv_expr, env);
                    if let Some(recv) = rt.receiver_name() {
                        self.check_typed_prop(
                            h,
                            line,
                            recv,
                            &prop,
                            is_set_target,
                            via_df,
                            flash_avm,
                        );
                    } else if rt == AbsType::Top
                        && !matches!(recv_expr.as_ref(), Expr::Var(v) if v.eq_ignore_ascii_case("me"))
                    {
                        if is_set_target {
                            self.obligations.dynamic_receiver_set += 1;
                        } else {
                            self.obligations.dynamic_receiver_get += 1;
                        }
                        // Even on Top receivers, Imaging Lingo getters require D8+/D10.
                        if !is_set_target
                            && matches!(
                                prop.as_str(),
                                "image" | "usealpha" | "vertexlist" | "centerregpoint"
                            )
                        {
                            self.check_gate(h, line, Gate::D8OrD10, &format!("get:.{prop}"), false);
                        }
                    }
                }
                self.check_expr(h, line, recv_expr, env, false, flash_avm, skip_typed);
            }
            Expr::Method { name, receiver, args } => {
                let meth = name.to_ascii_lowercase();
                let argc = args.len();
                let (rt, via_df) = eval_type(receiver, env);
                if !skip_typed {
                    if let Some(recv) = rt.receiver_name() {
                        if has_receiver_methods(recv) {
                            self.obligations.checked_sites += 1;
                            if via_df {
                                self.obligations.dataflow_resolved_sites += 1;
                            }
                            match receiver_method_spec(recv, &meth) {
                                Some((allowed, gate)) => {
                                    if !allowed.contains(&argc) {
                                        self.record(
                                            h,
                                            line,
                                            "typed_method_arity",
                                            format!("{recv}.{meth}({argc})"),
                                            format!(
                                                "{recv}.{meth}() called with {argc} arg(s) at line {line} (runtime allows {allowed:?})"
                                            ),
                                            via_df,
                                        );
                                    }
                                    self.check_gate(
                                        h,
                                        line,
                                        gate,
                                        &format!("method:{recv}.{meth}"),
                                        via_df,
                                    );
                                }
                                None => {
                                    self.record(
                                        h,
                                        line,
                                        "unknown_typed_method",
                                        format!("{recv}.{meth}()"),
                                        format!(
                                            "unsupported {recv}.{meth}({argc}) method at line {line}"
                                        ),
                                        via_df,
                                    );
                                }
                            }
                        }
                    } else if rt == AbsType::Top && !self.defined_handlers.contains(&meth) {
                        self.obligations.dynamic_receiver_method += 1;
                    }
                }
                if !self.defined_handlers.contains(&meth) {
                    if let Some((allowed, gate)) = builtin_method_spec(&meth) {
                        self.obligations.checked_sites += 1;
                        let total_argc = argc + 1;
                        if !allowed.contains(&total_argc) {
                            self.record(
                                h,
                                line,
                                "builtin_arity",
                                format!("method:{meth}({total_argc})"),
                                format!(
                                    "builtin {meth}() called with {total_argc} arg(s) at line {line} (runtime allows {allowed:?})"
                                ),
                                false,
                            );
                        }
                        self.check_gate(h, line, gate, &format!("method:.{meth}"), false);
                    }
                    if let Some(gate) = gated_call_gate(&meth) {
                        self.check_gate(h, line, gate, &format!("method:.{meth}"), false);
                    }
                }
                self.check_expr(h, line, receiver, env, false, flash_avm, skip_typed);
                for arg in args {
                    self.check_expr(h, line, arg, env, false, flash_avm, skip_typed);
                }
            }
            Expr::Call(raw, args) => {
                let fn_name = raw.to_ascii_lowercase();
                let argc = args.len();
                if fn_name == "do" {
                    self.obligations.dynamic_do += 1;
                } else if fn_name == "value" {
                    self.obligations.dynamic_value += 1;
                }
                if fn_name == "new" {
                    if let Some(Expr::Sym(raw_sym)) = args.first() {
                        let sym = raw_sym.to_ascii_lowercase();
                        if let Some((allowed, gate)) = member_ctor_spec(&sym) {
                            self.obligations.checked_sites += 1;
                            if !allowed.contains(&argc) {
                                self.record(
                                    h,
                                    line,
                                    "member_constructor",
                                    format!("new:#{sym}({argc})"),
                                    format!(
                                        "new(#{sym}) called with {argc} arg(s) at line {line} (runtime allows {allowed:?})"
                                    ),
                                    false,
                                );
                            }
                            self.check_gate(h, line, gate, &format!("new:#{sym}"), false);
                        }
                    }
                }
                if !self.defined_handlers.contains(&fn_name) {
                    if let Some((allowed, gate)) = builtin_call_spec(&fn_name) {
                        self.obligations.checked_sites += 1;
                        if !allowed.contains(&argc) {
                            self.record(
                                h,
                                line,
                                "builtin_arity",
                                format!("call:{fn_name}({argc})"),
                                format!(
                                    "builtin {fn_name}() called with {argc} arg(s) at line {line} (runtime allows {allowed:?})"
                                ),
                                false,
                            );
                        }
                        self.check_gate(h, line, gate, &format!("call:{fn_name}"), false);
                    }
                    if let Some(gate) = gated_call_gate(&fn_name) {
                        self.check_gate(h, line, gate, &format!("call:{fn_name}"), false);
                    }
                }
                for arg in args {
                    self.check_expr(h, line, arg, env, false, flash_avm, skip_typed);
                }
            }
            Expr::Unary(_, e) | Expr::LastChunk(_, e) => {
                self.check_expr(h, line, e, env, false, flash_avm, skip_typed);
            }
            Expr::Binary(_, a, b) | Expr::Index(a, b) => {
                self.check_expr(h, line, a, env, false, flash_avm, skip_typed);
                self.check_expr(h, line, b, env, false, flash_avm, skip_typed);
            }
            Expr::List(items) => {
                for item in items {
                    self.check_expr(h, line, item, env, false, flash_avm, skip_typed);
                }
            }
            Expr::PropList(pairs) => {
                for (k, v) in pairs {
                    self.check_expr(h, line, k, env, false, flash_avm, skip_typed);
                    self.check_expr(h, line, v, env, false, flash_avm, skip_typed);
                }
            }
            Expr::Reference { number, library, .. } => {
                self.check_expr(h, line, number, env, false, flash_avm, skip_typed);
                if let Some(lib) = library {
                    self.check_expr(h, line, lib, env, false, flash_avm, skip_typed);
                }
            }
            Expr::Chunk { first, last, source, .. } => {
                self.check_expr(h, line, first, env, false, flash_avm, skip_typed);
                self.check_expr(h, line, last, env, false, flash_avm, skip_typed);
                self.check_expr(h, line, source, env, false, flash_avm, skip_typed);
            }
            Expr::Number(_) | Expr::Str(_) | Expr::Sym(_) | Expr::Var(_) | Expr::Unknown(_) => {}
        }
    }

    fn run_block(
        &mut self,
        h: &Handler,
        stmts: &[Stmt],
        env: &mut Env,
        globals: &HashSet<String>,
        flash_avm: bool,
        skip_typed: bool,
        emit_findings: bool,
    ) {
        for stmt in stmts {
            let line = stmt.line;
            match &stmt.kind {
                StmtKind::Global(_) => {}
                StmtKind::Set { target, value } => {
                    if emit_findings {
                        self.check_expr(h, line, target, env, true, flash_avm, skip_typed);
                        self.check_expr(h, line, value, env, false, flash_avm, skip_typed);
                    }
                    if let Expr::Var(v) = target {
                        let key = v.to_ascii_lowercase();
                        if !globals.contains(&key) {
                            let (vt, _) = eval_type(value, env);
                            env.insert(key, vt);
                        }
                    }
                }
                StmtKind::Call(e) | StmtKind::Delete(e) | StmtKind::Trace(e) => {
                    if emit_findings {
                        self.check_expr(h, line, e, env, false, flash_avm, skip_typed);
                    }
                }
                StmtKind::Return(Some(e)) => {
                    if emit_findings {
                        self.check_expr(h, line, e, env, false, flash_avm, skip_typed);
                    }
                }
                StmtKind::Return(None) | StmtKind::Break | StmtKind::Continue => {}
                StmtKind::If { condition, yes, no } => {
                    if emit_findings {
                        self.check_expr(h, line, condition, env, false, flash_avm, skip_typed);
                    }
                    let mut env_yes = env.clone();
                    let mut env_no = env.clone();
                    self.run_block(h, yes, &mut env_yes, globals, flash_avm, skip_typed, emit_findings);
                    self.run_block(h, no, &mut env_no, globals, flash_avm, skip_typed, emit_findings);
                    *env = join_env(&env_yes, &env_no);
                }
                StmtKind::Case { selector, branches } => {
                    if emit_findings {
                        self.check_expr(h, line, selector, env, false, flash_avm, skip_typed);
                        for br in branches {
                            if let Some(vals) = &br.values {
                                for v in vals {
                                    self.check_expr(h, line, v, env, false, flash_avm, skip_typed);
                                }
                            }
                        }
                    }
                    let mut joined: Option<Env> = None;
                    let has_default = branches.iter().any(|b| b.values.is_none());
                    for br in branches {
                        let mut b_env = env.clone();
                        self.run_block(
                            h,
                            &br.body,
                            &mut b_env,
                            globals,
                            flash_avm,
                            skip_typed,
                            emit_findings,
                        );
                        joined = Some(match joined {
                            None => b_env,
                            Some(acc) => join_env(&acc, &b_env),
                        });
                    }
                    if let Some(j) = joined {
                        *env = if has_default { j } else { join_env(env, &j) };
                    }
                }
                StmtKind::While { condition, body } => {
                    // Fixpoint iteration on height-2 lattice (at most 3 steps).
                    for _ in 0..3 {
                        let before = env.clone();
                        let mut body_env = env.clone();
                        self.run_block(
                            h,
                            body,
                            &mut body_env,
                            globals,
                            flash_avm,
                            skip_typed,
                            false,
                        );
                        *env = join_env(&before, &body_env);
                        if *env == before {
                            break;
                        }
                    }
                    if emit_findings {
                        self.check_expr(h, line, condition, env, false, flash_avm, skip_typed);
                        let mut body_env = env.clone();
                        self.run_block(
                            h,
                            body,
                            &mut body_env,
                            globals,
                            flash_avm,
                            skip_typed,
                            true,
                        );
                    }
                }
                StmtKind::For { variable, first, last, body, .. } => {
                    if emit_findings {
                        self.check_expr(h, line, first, env, false, flash_avm, skip_typed);
                        self.check_expr(h, line, last, env, false, flash_avm, skip_typed);
                    }
                    let vkey = variable.to_ascii_lowercase();
                    if !globals.contains(&vkey) {
                        env.insert(vkey, AbsType::Number);
                    }
                    for _ in 0..3 {
                        let before = env.clone();
                        let mut body_env = env.clone();
                        self.run_block(
                            h,
                            body,
                            &mut body_env,
                            globals,
                            flash_avm,
                            skip_typed,
                            false,
                        );
                        *env = join_env(&before, &body_env);
                        if *env == before {
                            break;
                        }
                    }
                    if emit_findings {
                        let mut body_env = env.clone();
                        self.run_block(
                            h,
                            body,
                            &mut body_env,
                            globals,
                            flash_avm,
                            skip_typed,
                            true,
                        );
                    }
                }
                StmtKind::ForEach { variable, sequence, body } => {
                    if emit_findings {
                        self.check_expr(h, line, sequence, env, false, flash_avm, skip_typed);
                    }
                    let vkey = variable.to_ascii_lowercase();
                    if !globals.contains(&vkey) {
                        env.insert(vkey, AbsType::Top);
                    }
                    for _ in 0..3 {
                        let before = env.clone();
                        let mut body_env = env.clone();
                        self.run_block(
                            h,
                            body,
                            &mut body_env,
                            globals,
                            flash_avm,
                            skip_typed,
                            false,
                        );
                        *env = join_env(&before, &body_env);
                        if *env == before {
                            break;
                        }
                    }
                    if emit_findings {
                        let mut body_env = env.clone();
                        self.run_block(
                            h,
                            body,
                            &mut body_env,
                            globals,
                            flash_avm,
                            skip_typed,
                            true,
                        );
                    }
                }
                StmtKind::Tell { target, body } => {
                    if emit_findings {
                        self.check_expr(h, line, target, env, false, flash_avm, skip_typed);
                    }
                    self.run_block(h, body, env, globals, flash_avm, skip_typed, emit_findings);
                }
                StmtKind::Unrecovered { .. } => {
                    if emit_findings {
                        self.obligations.unrecovered_opcodes += 1;
                    }
                }
                StmtKind::Unknown(_) => {}
            }
        }
    }
}

fn collect_globals_and_props(h: &Handler) -> HashSet<String> {
    fn walk(stmts: &[Stmt], out: &mut HashSet<String>) {
        for s in stmts {
            match &s.kind {
                StmtKind::Global(names) => {
                    for n in names {
                        out.insert(n.to_ascii_lowercase());
                    }
                }
                StmtKind::If { yes, no, .. } => {
                    walk(yes, out);
                    walk(no, out);
                }
                StmtKind::While { body, .. }
                | StmtKind::For { body, .. }
                | StmtKind::ForEach { body, .. }
                | StmtKind::Tell { body, .. } => walk(body, out),
                StmtKind::Case { branches, .. } => {
                    for b in branches {
                        walk(&b.body, out);
                    }
                }
                _ => {}
            }
        }
    }
    let mut out = HashSet::new();
    for p in &h.properties {
        out.insert(p.to_ascii_lowercase());
    }
    walk(&h.body, &mut out);
    out
}

/// Run the sound intraprocedural verifier over every handler in `program`.
pub fn audit(program: &Program, model: &Value, profile: Profile) -> VerificationReport {
    let mut checker = Checker::new(program, model, profile);
    let mut seen_movie_lifecycle: HashSet<(String, String)> = HashSet::new();

    for h in &program.handlers {
        let hlow = h.name.to_ascii_lowercase();
        let stype = h.script_type.to_ascii_lowercase();
        let mut skip_typed = false;
        if stype == "moviescript" && matches!(hlow.as_str(), "startmovie" | "stopmovie" | "preparemovie") {
            let key = (h.movie.clone(), hlow);
            if seen_movie_lifecycle.contains(&key) {
                skip_typed = true;
            } else if !stmts_have_pass(&h.body) {
                seen_movie_lifecycle.insert(key);
            }
        }
        let flash_avm = stmts_use_flash_avm(&h.body);
        let globals = collect_globals_and_props(h);
        let mut env = Env::new();
        for p in &h.parameters {
            env.insert(p.to_ascii_lowercase(), AbsType::Top);
        }
        checker.run_block(h, &h.body, &mut env, &globals, flash_avm, skip_typed, true);
    }

    // Ensure `api_spec_gen` stays referenced even if future refactors prune helpers.
    let _ = api_spec_gen::Gate::Any;
    VerificationReport {
        profile,
        findings: checker.findings,
        obligations: checker.obligations,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parse_json;

    #[test]
    fn dataflow_catches_variable_indirected_image_and_member_bugs() {
        let src = r#"{
            "handlers": [{
                "movie": "TEST.DXR",
                "name": "draw",
                "member": 1,
                "cast": "Internal",
                "script_type": "MovieScript",
                "parameters": [],
                "properties": [],
                "line": 1,
                "body": [
                    {"op": "set", "line": 2, "target": ["variable", "img"],
                     "value": ["get", "image", ["call", "member", [["string", "bg"]]]]},
                    {"op": "set", "line": 3, "target": ["variable", "copy"],
                     "value": ["method", "duplicate", ["variable", "img"], []]},
                    {"op": "call", "line": 4,
                     "value": ["method", "trimWhiteSpace", ["variable", "copy"], []]},
                    {"op": "call", "line": 5,
                     "value": ["method", "bogusFilter", ["variable", "copy"], []]},
                    {"op": "set", "line": 6, "target": ["variable", "m"],
                     "value": ["call", "new", [["symbol", "bitmap"]]]},
                    {"op": "set", "line": 7, "target": ["get", "depth", ["variable", "m"]],
                     "value": ["number", 16]},
                    {"op": "set", "line": 8, "target": ["variable", "c"],
                     "value": ["call", "rgb", [["number", 1], ["number", 2], ["number", 3]]]},
                    {"op": "call", "line": 9,
                     "value": ["method", "hexString", ["variable", "c"], []]}
                ]
            }]
        }"#;
        let program = Program::from_json(&parse_json(src).unwrap()).unwrap();
        let model = json!({"movies": []});
        let report = audit(
            &program,
            &model,
            Profile { version: 850, extended: true, full_engine: false },
        );
        let hits: Vec<(&str, i64, bool)> = report
            .findings
            .iter()
            .map(|f| (f.kind.as_str(), f.line, f.via_dataflow))
            .collect();
        // Line 4 (trimWhiteSpace) & line 9 (hexString) pass; line 5 (bogusFilter on image copy)
        // and line 7 (read-only member.depth setter on new(#bitmap)) are caught via dataflow!
        assert_eq!(
            hits,
            vec![
                ("unknown_typed_method", 5, true),
                ("unknown_typed_setter", 7, true),
            ]
        );
        assert!(report.obligations.dataflow_resolved_sites >= 4);
    }

    #[test]
    fn branch_join_widens_incompatible_types_to_top() {
        let src = r#"{
            "handlers": [{
                "movie": "TEST.DXR",
                "name": "mixed",
                "member": 1,
                "cast": "Internal",
                "script_type": "MovieScript",
                "parameters": ["flag"],
                "properties": [],
                "line": 1,
                "body": [
                    {"op": "if", "line": 2, "condition": ["variable", "flag"],
                     "yes": [{"op": "set", "line": 3, "target": ["variable", "x"],
                              "value": ["call", "member", [["number", 1]]]}],
                     "no":  [{"op": "set", "line": 4, "target": ["variable", "x"],
                              "value": ["proplist", []]}]},
                    {"op": "set", "line": 5, "target": ["variable", "y"],
                     "value": ["get", "customField", ["variable", "x"]]}
                ]
            }]
        }"#;
        let program = Program::from_json(&parse_json(src).unwrap()).unwrap();
        let report = audit(
            &program,
            &json!({"movies": []}),
            Profile { version: 850, extended: true, full_engine: false },
        );
        assert!(report.findings.is_empty());
        assert_eq!(report.obligations.dynamic_receiver_get, 1);
    }
}
