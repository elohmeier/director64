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
    receiver_set_gate, the_get_gate, the_set_gate, xtra_call_gate,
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
    Date,
    Image,
    Member,
    Point,
    Rect,
    Script,
    Sound,
    Sprite,
    Stage,
    Timeout,
    Window,
    Xtra,
    XtraInst(&'static str),
    Top,
}

fn xtra_receiver_kind(name: &str) -> Option<&'static str> {
    match name.to_ascii_lowercase().as_str() {
        "fileio" => Some("xtra_fileio"),
        "filextra4" => Some("xtra_filextra4"),
        "printomatic" => Some("xtra_printomatic"),
        "sharpexport" => Some("xtra_sharpexport"),
        "directimage" => Some("xtra_directimage"),
        "mui" => Some("xtra_mui"),
        "paintx" => Some("xtra_paintx"),
        "xmlparser" => Some("xtra_xmlparser"),
        "glu32" => Some("xtra_glu32"),
        "amplitude" => Some("xtra_amplitude"),
        _ => None,
    }
}

fn is_xtra_prefix(name: &str) -> bool {
    name.starts_with("ba")
        || name.starts_with("fx_")
        || name.starts_with("dos")
        || name.starts_with("mt_")
        || name.starts_with("glu")
        || name.starts_with("amp")
        || name.starts_with("bgall")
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
            Self::Date => Some("date"),
            Self::Image => Some("image"),
            Self::List => Some("list"),
            Self::Member => Some("member"),
            Self::Point => Some("point"),
            Self::PropList => Some("proplist"),
            Self::Rect => Some("rect"),
            Self::Script => Some("script"),
            Self::Sound => Some("sound"),
            Self::Sprite => Some("sprite"),
            Self::Stage => Some("stage"),
            Self::Timeout => Some("timeout"),
            Self::Window => Some("window"),
            Self::Xtra => Some("xtra"),
            Self::XtraInst(kind) => Some(kind),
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

struct ScopeCtx<'a> {
    script_props: &'a Env,
    globals: &'a Env,
    returns: &'a Env,
}

fn is_void_expr(expr: &Expr) -> bool {
    match expr {
        Expr::Var(v) => v.eq_ignore_ascii_case("void"),
        Expr::Call(n, args) => n.eq_ignore_ascii_case("void") && args.is_empty(),
        _ => false,
    }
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
            "xtra" => match args.first() {
                Some(Expr::Str(s)) | Some(Expr::Sym(s)) => {
                    xtra_receiver_kind(s).map_or(AbsType::Xtra, AbsType::XtraInst)
                }
                _ => AbsType::Xtra,
            },
            "rgb" | "paletteindex" | "color" => AbsType::Color,
            "image" => AbsType::Image,
            "point" => AbsType::Point,
            "rect" => AbsType::Rect,
            "date" => AbsType::Date,
            "new" => match args.first() {
                Some(Expr::Sym(sym))
                    if member_ctor_spec(&sym.to_ascii_lowercase()).is_some() =>
                {
                    AbsType::Member
                }
                Some(first) => match syntax_receiver(first) {
                    AbsType::XtraInst(kind) => AbsType::XtraInst(kind),
                    _ => AbsType::Top,
                },
                _ => AbsType::Top,
            },
            _ => AbsType::Top,
        },
        Expr::Get(prop, _) => match prop.to_ascii_lowercase().as_str() {
            "image" | "picture" => AbsType::Image,
            "script" => AbsType::Script,
            _ => AbsType::Top,
        },
        Expr::The(prop) => match prop.to_ascii_lowercase().as_str() {
            "stage" => AbsType::Stage,
            "mouseloc" | "clickloc" => AbsType::Point,
            "systemdate" => AbsType::Date,
            "mousemember" => AbsType::Member,
            _ => AbsType::Top,
        },
        _ => AbsType::Top,
    }
}

fn eval_type(expr: &Expr, env: &Env, ctx: &ScopeCtx<'_>) -> (AbsType, bool) {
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
            let key = name.to_ascii_lowercase();
            let t = env
                .get(&key)
                .or_else(|| ctx.script_props.get(&key))
                .or_else(|| ctx.globals.get(&key))
                .copied()
                .unwrap_or(AbsType::Top);
            (t, t.receiver_name().is_some())
        }
        Expr::Call(name, _) => {
            let t = ctx
                .returns
                .get(&name.to_ascii_lowercase())
                .copied()
                .unwrap_or(AbsType::Top);
            (t, t.receiver_name().is_some())
        }
        Expr::Get(prop, recv) => {
            let plow = prop.to_ascii_lowercase();
            if matches!(recv.as_ref(), Expr::Var(v) if v.eq_ignore_ascii_case("me")) {
                let t = ctx.script_props.get(&plow).copied().unwrap_or(AbsType::Top);
                return (t, t.receiver_name().is_some());
            }
            let (rt, _) = eval_type(recv, env, ctx);
            match (rt, plow.as_str()) {
                (AbsType::Sprite | AbsType::Sound, "member") => (AbsType::Member, true),
                (
                    AbsType::Member | AbsType::Stage | AbsType::Window | AbsType::Image,
                    "image" | "picture",
                ) => (AbsType::Image, false),
                (
                    AbsType::Sprite
                    | AbsType::Member
                    | AbsType::Image
                    | AbsType::Stage
                    | AbsType::Window,
                    "rect" | "defaultrect" | "drawrect" | "sourcerect" | "flashrect",
                ) => (AbsType::Rect, true),
                (
                    AbsType::Sprite | AbsType::Member | AbsType::Image,
                    "loc" | "regpoint" | "originpoint",
                ) => (AbsType::Point, true),
                (
                    AbsType::Sprite | AbsType::Member,
                    "color" | "bgcolor" | "fillcolor" | "strokecolor",
                ) => (AbsType::Color, true),
                _ => (AbsType::Top, false),
            }
        }
        Expr::Method { name, receiver, .. } => {
            let (rt, _) = eval_type(receiver, env, ctx);
            let mlow = name.to_ascii_lowercase();
            match (rt, mlow.as_str()) {
                (
                    AbsType::Image,
                    "crop" | "duplicate" | "extractalpha" | "createmask" | "creatematte"
                    | "trimwhitespace",
                ) => (AbsType::Image, true),
                (AbsType::Member, "duplicate") => (AbsType::Member, true),
                (AbsType::Member, "charpostoloc") => (AbsType::Point, true),
                (
                    AbsType::Rect,
                    "duplicate" | "inflate" | "offset" | "intersect" | "union" | "map",
                ) => (AbsType::Rect, true),
                (AbsType::Point, "duplicate" | "map") => (AbsType::Point, true),
                (AbsType::List, "duplicate") => (AbsType::List, true),
                (AbsType::PropList, "duplicate") => (AbsType::PropList, true),
                (AbsType::XtraInst(kind), "new") => (AbsType::XtraInst(kind), false),
                _ => {
                    let t = ctx.returns.get(&mlow).copied().unwrap_or(AbsType::Top);
                    (t, t.receiver_name().is_some())
                }
            }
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
                    "newobject"
                        | "setvariable"
                        | "getvariable"
                        | "gotoframe"
                        | "setflashproperty"
                        | "getflashproperty"
                        | "settextformat"
                        | "gettextformat"
                ) || expr_uses(receiver)
                    || args.iter().any(expr_uses)
            }
            Expr::Get(prop, e) => {
                matches!(prop.to_ascii_lowercase().as_str(), "_root" | "_level0") || expr_uses(e)
            }
            Expr::Unary(_, e)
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
        // Flash sprites route arbitrary ActionScript child clip/variable names
        // (e.g. `sprite.ball_mc`, `sprite.my_txt`, `sprite.hs_array`) through
        // `d10_flash_get`/`d10_flash_set` at runtime on D10/full_engine.
        let d10 = self.profile.version >= 850 || self.profile.full_engine;
        if recv == "sprite" && flash_avm && d10 {
            let known_gate = if is_set {
                receiver_set_gate(recv, prop)
            } else {
                receiver_get_gate(recv, prop)
            };
            if let Some(gate) = known_gate {
                self.obligations.checked_sites += 1;
                if via_dataflow {
                    self.obligations.dataflow_resolved_sites += 1;
                }
                let kind = if is_set { "set" } else { "get" };
                self.check_gate(h, line, gate, &format!("{kind}:{recv}.{prop}"), via_dataflow);
            }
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
        ctx: &ScopeCtx<'_>,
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
                self.check_expr(h, line, value, env, ctx, false, flash_avm, skip_typed);
            }
            Expr::Get(name, recv_expr) => {
                let prop = name.to_ascii_lowercase();
                // `x.chars.count` / `.words.count` / `.items.count` / `.lines.count`
                // lowers directly to `LB_CHUNK_COUNT` in `compiler.rs`.
                if !is_set_target
                    && prop == "count"
                    && let Expr::Get(inner, source) = recv_expr.as_ref()
                    && matches!(
                        inner.to_ascii_lowercase().as_str(),
                        "chars" | "words" | "items" | "lines"
                    )
                {
                    self.obligations.checked_sites += 1;
                    self.check_expr(h, line, source, env, ctx, false, flash_avm, skip_typed);
                    return;
                }
                if !skip_typed {
                    let (rt, via_df) = eval_type(recv_expr, env, ctx);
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
                self.check_expr(h, line, recv_expr, env, ctx, false, flash_avm, skip_typed);
            }
            Expr::Method { name, receiver, args } => {
                let meth = name.to_ascii_lowercase();
                let argc = args.len();
                let (rt, via_df) = eval_type(receiver, env, ctx);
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
                                    if recv.starts_with("xtra_")
                                        && let Some(gate) = xtra_call_gate(&meth)
                                    {
                                        self.check_gate(
                                            h,
                                            line,
                                            gate,
                                            &format!("method:{recv}.{meth}"),
                                            via_df,
                                        );
                                    } else {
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
                self.check_expr(h, line, receiver, env, ctx, false, flash_avm, skip_typed);
                for arg in args {
                    self.check_expr(h, line, arg, env, ctx, false, flash_avm, skip_typed);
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
                    // Classic Xtra instance function-call syntax: `method(xtraInst, args...)`.
                    if fn_name != "new"
                        && builtin_call_spec(&fn_name).is_none()
                        && let Some(first) = args.first()
                    {
                        let (ft, via_df) = eval_type(first, env, ctx);
                        if let AbsType::XtraInst(xkind) = ft
                            && has_receiver_methods(xkind)
                        {
                            let method_argc = argc - 1;
                            self.obligations.checked_sites += 1;
                            if via_df {
                                self.obligations.dataflow_resolved_sites += 1;
                            }
                            match receiver_method_spec(xkind, &fn_name) {
                                Some((allowed, gate)) => {
                                    if !allowed.contains(&method_argc) {
                                        self.record(
                                            h,
                                            line,
                                            "typed_method_arity",
                                            format!("{xkind}.{fn_name}({method_argc})"),
                                            format!(
                                                "{xkind}.{fn_name}() called with {method_argc} arg(s) at line {line} (runtime allows {allowed:?})"
                                            ),
                                            via_df,
                                        );
                                    }
                                    self.check_gate(
                                        h,
                                        line,
                                        gate,
                                        &format!("xtra_call:{xkind}.{fn_name}"),
                                        via_df,
                                    );
                                }
                                None => {
                                    self.record(
                                        h,
                                        line,
                                        "unknown_typed_method",
                                        format!("{xkind}.{fn_name}()"),
                                        format!(
                                            "unsupported {xkind}.{fn_name}({method_argc}) method at line {line}"
                                        ),
                                        via_df,
                                    );
                                }
                            }
                        }
                    }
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
                    if let Some(gate) = xtra_call_gate(&fn_name) {
                        self.obligations.checked_sites += 1;
                        self.check_gate(h, line, gate, &format!("xtra:{fn_name}"), false);
                    } else if is_xtra_prefix(&fn_name) && builtin_call_spec(&fn_name).is_none() {
                        self.record(
                            h,
                            line,
                            "unknown_xtra_call",
                            format!("xtra:{fn_name}"),
                            format!("unsupported Xtra function `{fn_name}()` at line {line}"),
                            false,
                        );
                    }
                }
                for arg in args {
                    self.check_expr(h, line, arg, env, ctx, false, flash_avm, skip_typed);
                }
            }
            Expr::Unary(_, e) | Expr::LastChunk(_, e) => {
                self.check_expr(h, line, e, env, ctx, false, flash_avm, skip_typed);
            }
            Expr::Binary(_, a, b) | Expr::Index(a, b) => {
                self.check_expr(h, line, a, env, ctx, false, flash_avm, skip_typed);
                self.check_expr(h, line, b, env, ctx, false, flash_avm, skip_typed);
            }
            Expr::List(items) => {
                for item in items {
                    self.check_expr(h, line, item, env, ctx, false, flash_avm, skip_typed);
                }
            }
            Expr::PropList(pairs) => {
                for (k, v) in pairs {
                    self.check_expr(h, line, k, env, ctx, false, flash_avm, skip_typed);
                    self.check_expr(h, line, v, env, ctx, false, flash_avm, skip_typed);
                }
            }
            Expr::Reference { number, library, .. } => {
                self.check_expr(h, line, number, env, ctx, false, flash_avm, skip_typed);
                if let Some(lib) = library {
                    self.check_expr(h, line, lib, env, ctx, false, flash_avm, skip_typed);
                }
            }
            Expr::Chunk { first, last, source, .. } => {
                self.check_expr(h, line, first, env, ctx, false, flash_avm, skip_typed);
                self.check_expr(h, line, last, env, ctx, false, flash_avm, skip_typed);
                self.check_expr(h, line, source, env, ctx, false, flash_avm, skip_typed);
            }
            Expr::Number(_) | Expr::Str(_) | Expr::Sym(_) | Expr::Var(_) | Expr::Unknown(_) => {}
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn run_block(
        &mut self,
        h: &Handler,
        stmts: &[Stmt],
        env: &mut Env,
        ctx: &ScopeCtx<'_>,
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
                        self.check_expr(h, line, target, env, ctx, true, flash_avm, skip_typed);
                        self.check_expr(h, line, value, env, ctx, false, flash_avm, skip_typed);
                    }
                    if let Expr::Var(v) = target {
                        let key = v.to_ascii_lowercase();
                        if !globals.contains(&key) {
                            let (vt, _) = eval_type(value, env, ctx);
                            env.insert(key, vt);
                        }
                    }
                }
                StmtKind::Call(e) | StmtKind::Delete(e) | StmtKind::Trace(e) => {
                    if emit_findings {
                        self.check_expr(h, line, e, env, ctx, false, flash_avm, skip_typed);
                    }
                }
                StmtKind::Return(Some(e)) => {
                    if emit_findings {
                        self.check_expr(h, line, e, env, ctx, false, flash_avm, skip_typed);
                    }
                }
                StmtKind::Return(None) | StmtKind::Break | StmtKind::Continue => {}
                StmtKind::If { condition, yes, no } => {
                    if emit_findings {
                        self.check_expr(h, line, condition, env, ctx, false, flash_avm, skip_typed);
                    }
                    let mut env_yes = env.clone();
                    let mut env_no = env.clone();
                    self.run_block(h, yes, &mut env_yes, ctx, globals, flash_avm, skip_typed, emit_findings);
                    self.run_block(h, no, &mut env_no, ctx, globals, flash_avm, skip_typed, emit_findings);
                    *env = join_env(&env_yes, &env_no);
                }
                StmtKind::Case { selector, branches } => {
                    if emit_findings {
                        self.check_expr(h, line, selector, env, ctx, false, flash_avm, skip_typed);
                        for br in branches {
                            if let Some(vals) = &br.values {
                                for v in vals {
                                    self.check_expr(h, line, v, env, ctx, false, flash_avm, skip_typed);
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
                            ctx,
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
                            ctx,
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
                        self.check_expr(h, line, condition, env, ctx, false, flash_avm, skip_typed);
                        let mut body_env = env.clone();
                        self.run_block(
                            h,
                            body,
                            &mut body_env,
                            ctx,
                            globals,
                            flash_avm,
                            skip_typed,
                            true,
                        );
                    }
                }
                StmtKind::For { variable, first, last, body, .. } => {
                    if emit_findings {
                        self.check_expr(h, line, first, env, ctx, false, flash_avm, skip_typed);
                        self.check_expr(h, line, last, env, ctx, false, flash_avm, skip_typed);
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
                            ctx,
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
                            ctx,
                            globals,
                            flash_avm,
                            skip_typed,
                            true,
                        );
                    }
                }
                StmtKind::ForEach { variable, sequence, body } => {
                    if emit_findings {
                        self.check_expr(h, line, sequence, env, ctx, false, flash_avm, skip_typed);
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
                            ctx,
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
                            ctx,
                            globals,
                            flash_avm,
                            skip_typed,
                            true,
                        );
                    }
                }
                StmtKind::Tell { target, body } => {
                    if emit_findings {
                        self.check_expr(h, line, target, env, ctx, false, flash_avm, skip_typed);
                    }
                    self.run_block(h, body, env, ctx, globals, flash_avm, skip_typed, emit_findings);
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

fn collect_declared_globals(stmts: &[Stmt], out: &mut HashSet<String>) {
    for s in stmts {
        match &s.kind {
            StmtKind::Global(names) => {
                for n in names {
                    out.insert(n.to_ascii_lowercase());
                }
            }
            StmtKind::If { yes, no, .. } => {
                collect_declared_globals(yes, out);
                collect_declared_globals(no, out);
            }
            StmtKind::While { body, .. }
            | StmtKind::For { body, .. }
            | StmtKind::ForEach { body, .. }
            | StmtKind::Tell { body, .. } => collect_declared_globals(body, out),
            StmtKind::Case { branches, .. } => {
                for b in branches {
                    collect_declared_globals(&b.body, out);
                }
            }
            _ => {}
        }
    }
}

fn walk_stmts<'a, F: FnMut(&'a Stmt)>(stmts: &'a [Stmt], f: &mut F) {
    for s in stmts {
        f(s);
        match &s.kind {
            StmtKind::If { yes, no, .. } => {
                walk_stmts(yes, f);
                walk_stmts(no, f);
            }
            StmtKind::While { body, .. }
            | StmtKind::For { body, .. }
            | StmtKind::ForEach { body, .. }
            | StmtKind::Tell { body, .. } => walk_stmts(body, f),
            StmtKind::Case { branches, .. } => {
                for b in branches {
                    walk_stmts(&b.body, f);
                }
            }
            _ => {}
        }
    }
}

fn infer_return_types(program: &Program) -> Env {
    let empty = Env::new();
    let ctx = ScopeCtx {
        script_props: &empty,
        globals: &empty,
        returns: &empty,
    };
    let mut joined: Env = Env::new();
    for h in &program.handlers {
        let hname = h.name.to_ascii_lowercase();
        walk_stmts(&h.body, &mut |s| {
            if let StmtKind::Return(Some(expr)) = &s.kind {
                let (t, _) = eval_type(expr, &empty, &ctx);
                let cur = joined.get(&hname).copied().unwrap_or(AbsType::Bot);
                joined.insert(hname.clone(), cur.join(t));
            }
        });
    }
    joined.retain(|_, v| !matches!(*v, AbsType::Bot | AbsType::Top));
    joined
}

fn infer_global_types(program: &Program, returns: &Env) -> Env {
    let empty = Env::new();
    let ctx = ScopeCtx {
        script_props: &empty,
        globals: &empty,
        returns,
    };
    let mut joined: Env = Env::new();
    for h in &program.handlers {
        let mut globs = HashSet::new();
        collect_declared_globals(&h.body, &mut globs);
        if globs.is_empty() {
            continue;
        }
        walk_stmts(&h.body, &mut |s| {
            if let StmtKind::Set { target: Expr::Var(v), value } = &s.kind {
                let key = v.to_ascii_lowercase();
                if globs.contains(&key) && !is_void_expr(value) {
                    let (t, _) = eval_type(value, &empty, &ctx);
                    let cur = joined.get(&key).copied().unwrap_or(AbsType::Bot);
                    joined.insert(key, cur.join(t));
                }
            }
        });
    }
    joined.retain(|_, v| !matches!(*v, AbsType::Bot | AbsType::Top));
    joined
}

fn infer_script_props(handlers: &[&Handler], globals: &Env, returns: &Env) -> Env {
    let sprops: HashSet<String> = handlers
        .iter()
        .flat_map(|h| h.properties.iter().map(|p| p.to_ascii_lowercase()))
        .collect();
    let empty = Env::new();
    let mut prop_env = Env::new();
    for _ in 0..3 {
        let mut next: Env = Env::new();
        let ctx = ScopeCtx {
            script_props: &prop_env,
            globals,
            returns,
        };
        for h in handlers {
            walk_stmts(&h.body, &mut |s| {
                if let StmtKind::Set { target, value } = &s.kind {
                    if is_void_expr(value) {
                        return;
                    }
                    let pname = match target {
                        Expr::Var(v) => {
                            let k = v.to_ascii_lowercase();
                            if sprops.contains(&k) { Some(k) } else { None }
                        }
                        Expr::Get(p, recv)
                            if matches!(recv.as_ref(), Expr::Var(v) if v.eq_ignore_ascii_case("me")) =>
                        {
                            Some(p.to_ascii_lowercase())
                        }
                        _ => None,
                    };
                    if let Some(key) = pname {
                        let (t, _) = eval_type(value, &empty, &ctx);
                        let cur = next.get(&key).copied().unwrap_or(AbsType::Bot);
                        next.insert(key, cur.join(t));
                    }
                }
            });
        }
        next.retain(|_, v| !matches!(*v, AbsType::Bot | AbsType::Top));
        if next == prop_env {
            break;
        }
        prop_env = next;
    }
    prop_env
}

fn is_engine_callback(name: &str) -> bool {
    matches!(
        name,
        "new"
            | "mousedown"
            | "mouseup"
            | "rightmousedown"
            | "rightmouseup"
            | "mouseenter"
            | "mouseleave"
            | "mousewithin"
            | "mouseupoutside"
            | "exitframe"
            | "enterframe"
            | "prepareframe"
            | "preparemovie"
            | "startmovie"
            | "stopmovie"
            | "beginsprite"
            | "endsprite"
            | "keydown"
            | "keyup"
            | "idle"
            | "timeout"
            | "stepframe"
            | "getpropertydescriptionlist"
            | "isoktoattach"
            | "getbehaviordescription"
            | "getbehaviortooltip"
            | "activatewindow"
            | "deactivatewindow"
            | "closewindow"
            | "resizewindow"
    )
}

fn infer_param_types(
    program: &Program,
    script_prop_envs: &HashMap<(String, String, i64), Env>,
    globals: &Env,
    returns: &Env,
) -> (HashMap<String, Vec<AbsType>>, HashMap<String, Vec<AbsType>>) {
    fn walk_expr(
        expr: &Expr,
        env: &Env,
        ctx: &ScopeCtx<'_>,
        call_out: &mut HashMap<String, Vec<AbsType>>,
        meth_out: &mut HashMap<String, Vec<AbsType>>,
    ) {
        match expr {
            Expr::Call(name, args) => {
                let hname = name.to_ascii_lowercase();
                if !is_engine_callback(&hname) && !args.is_empty() {
                    let entry = call_out.entry(hname).or_default();
                    if entry.len() < args.len() {
                        entry.resize(args.len(), AbsType::Bot);
                    }
                    for (i, a) in args.iter().enumerate() {
                        let (t, _) = eval_type(a, env, ctx);
                        entry[i] = entry[i].join(t);
                    }
                }
                for a in args {
                    walk_expr(a, env, ctx, call_out, meth_out);
                }
            }
            Expr::Method { name, receiver, args } => {
                let hname = name.to_ascii_lowercase();
                let (rt, _) = eval_type(receiver, env, ctx);
                if rt.receiver_name().is_none() && !is_engine_callback(&hname) && !args.is_empty() {
                    let entry = meth_out.entry(hname).or_default();
                    if entry.len() < args.len() {
                        entry.resize(args.len(), AbsType::Bot);
                    }
                    for (i, a) in args.iter().enumerate() {
                        let (t, _) = eval_type(a, env, ctx);
                        entry[i] = entry[i].join(t);
                    }
                }
                walk_expr(receiver, env, ctx, call_out, meth_out);
                for a in args {
                    walk_expr(a, env, ctx, call_out, meth_out);
                }
            }
            Expr::Get(_, e)
            | Expr::Unary(_, e)
            | Expr::LastChunk(_, e)
            | Expr::Property { value: e, .. } => walk_expr(e, env, ctx, call_out, meth_out),
            Expr::Binary(_, a, b) | Expr::Index(a, b) => {
                walk_expr(a, env, ctx, call_out, meth_out);
                walk_expr(b, env, ctx, call_out, meth_out);
            }
            Expr::List(items) => {
                for x in items {
                    walk_expr(x, env, ctx, call_out, meth_out);
                }
            }
            Expr::PropList(pairs) => {
                for (k, v) in pairs {
                    walk_expr(k, env, ctx, call_out, meth_out);
                    walk_expr(v, env, ctx, call_out, meth_out);
                }
            }
            Expr::Reference { number, library, .. } => {
                walk_expr(number, env, ctx, call_out, meth_out);
                if let Some(lib) = library {
                    walk_expr(lib, env, ctx, call_out, meth_out);
                }
            }
            Expr::Chunk { first, last, source, .. } => {
                walk_expr(first, env, ctx, call_out, meth_out);
                walk_expr(last, env, ctx, call_out, meth_out);
                walk_expr(source, env, ctx, call_out, meth_out);
            }
            _ => {}
        }
    }

    let empty = Env::new();
    let mut call_joined: HashMap<String, Vec<AbsType>> = HashMap::new();
    let mut meth_joined: HashMap<String, Vec<AbsType>> = HashMap::new();
    for h in &program.handlers {
        let skey = (h.movie.clone(), h.cast.clone(), h.member);
        let script_props = script_prop_envs.get(&skey).unwrap_or(&empty);
        let ctx = ScopeCtx { script_props, globals, returns };
        let mut local_env = Env::new();
        walk_stmts(&h.body, &mut |s| match &s.kind {
            StmtKind::Set { target, value } => {
                walk_expr(target, &local_env, &ctx, &mut call_joined, &mut meth_joined);
                walk_expr(value, &local_env, &ctx, &mut call_joined, &mut meth_joined);
                if let Expr::Var(v) = target {
                    let (vt, _) = eval_type(value, &local_env, &ctx);
                    local_env.insert(v.to_ascii_lowercase(), vt);
                }
            }
            StmtKind::Call(e)
            | StmtKind::Delete(e)
            | StmtKind::Trace(e)
            | StmtKind::Return(Some(e)) => {
                walk_expr(e, &local_env, &ctx, &mut call_joined, &mut meth_joined);
            }
            StmtKind::If { condition, .. } | StmtKind::While { condition, .. } => {
                walk_expr(condition, &local_env, &ctx, &mut call_joined, &mut meth_joined);
            }
            StmtKind::For { first, last, .. } => {
                walk_expr(first, &local_env, &ctx, &mut call_joined, &mut meth_joined);
                walk_expr(last, &local_env, &ctx, &mut call_joined, &mut meth_joined);
            }
            StmtKind::ForEach { sequence, .. } => {
                walk_expr(sequence, &local_env, &ctx, &mut call_joined, &mut meth_joined);
            }
            StmtKind::Case { selector, branches } => {
                walk_expr(selector, &local_env, &ctx, &mut call_joined, &mut meth_joined);
                for b in branches {
                    if let Some(vs) = &b.values {
                        for v in vs {
                            walk_expr(v, &local_env, &ctx, &mut call_joined, &mut meth_joined);
                        }
                    }
                }
            }
            StmtKind::Tell { target, .. } => {
                walk_expr(target, &local_env, &ctx, &mut call_joined, &mut meth_joined);
            }
            _ => {}
        });
    }
    let mut call_arities: HashMap<String, Option<usize>> = HashMap::new();
    let mut meth_arities: HashMap<String, Option<usize>> = HashMap::new();
    for h in &program.handlers {
        let key = h.name.to_ascii_lowercase();
        let has_me = h.parameters.first().is_some_and(|p| p.eq_ignore_ascii_case("me"));
        let effective = if has_me { h.parameters.len() - 1 } else { h.parameters.len() };
        let table = if has_me { &mut meth_arities } else { &mut call_arities };
        table
            .entry(key)
            .and_modify(|e| {
                if *e != Some(effective) {
                    *e = None;
                }
            })
            .or_insert(Some(effective));
    }
    call_joined.retain(|k, v| {
        call_arities.get(k).copied().flatten().is_some()
            && v.iter().any(|t| !matches!(t, AbsType::Bot | AbsType::Top))
    });
    meth_joined.retain(|k, v| {
        meth_arities.get(k).copied().flatten().is_some()
            && v.iter().any(|t| !matches!(t, AbsType::Bot | AbsType::Top))
    });
    (call_joined, meth_joined)
}

/// Run the sound whole-script & intraprocedural verifier over every handler in `program`.
pub fn audit(program: &Program, model: &Value, profile: Profile) -> VerificationReport {
    let mut checker = Checker::new(program, model, profile);
    let mut seen_movie_lifecycle: HashSet<(String, String)> = HashSet::new();

    let return_types = infer_return_types(program);
    let global_types = infer_global_types(program, &return_types);

    // Group handlers by script `(movie, cast, member)` for script-level property
    // type inference and Flash-AVM detection while preserving handler order.
    let mut script_groups: HashMap<(String, String, i64), Vec<&Handler>> = HashMap::new();
    for h in &program.handlers {
        script_groups
            .entry((h.movie.clone(), h.cast.clone(), h.member))
            .or_default()
            .push(h);
    }
    let mut script_prop_envs: HashMap<(String, String, i64), Env> = HashMap::new();
    let mut script_flash_avm: HashMap<(String, String, i64), bool> = HashMap::new();
    for (skey, group) in &script_groups {
        let penv = infer_script_props(group, &global_types, &return_types);
        if !penv.is_empty() {
            script_prop_envs.insert(skey.clone(), penv);
        }
        if group.iter().any(|h| stmts_use_flash_avm(&h.body)) {
            script_flash_avm.insert(skey.clone(), true);
        }
    }
    let (call_param_types, meth_param_types) =
        infer_param_types(program, &script_prop_envs, &global_types, &return_types);
    let empty_env = Env::new();

    for h in &program.handlers {
        let hlow = h.name.to_ascii_lowercase();
        let stype = h.script_type.to_ascii_lowercase();
        let mut skip_typed = false;
        if stype == "moviescript" && matches!(hlow.as_str(), "startmovie" | "stopmovie" | "preparemovie") {
            let key = (h.movie.clone(), hlow.clone());
            if seen_movie_lifecycle.contains(&key) {
                skip_typed = true;
            } else if !stmts_have_pass(&h.body) {
                seen_movie_lifecycle.insert(key);
            }
        }
        let skey = (h.movie.clone(), h.cast.clone(), h.member);
        let flash_avm = script_flash_avm.get(&skey).copied().unwrap_or(false);
        let script_props = script_prop_envs.get(&skey).unwrap_or(&empty_env);
        let ctx = ScopeCtx {
            script_props,
            globals: &global_types,
            returns: &return_types,
        };
        let globals = collect_globals_and_props(h);
        let mut env = Env::new();
        let has_me = h.parameters.first().is_some_and(|p| p.eq_ignore_ascii_case("me"));
        let inferred_params = if has_me {
            meth_param_types.get(&hlow)
        } else {
            call_param_types.get(&hlow)
        };
        let mut arg_idx = 0usize;
        for p in &h.parameters {
            let plow = p.to_ascii_lowercase();
            if plow == "me" {
                env.insert(plow, AbsType::Top);
                continue;
            }
            let pt = inferred_params
                .and_then(|v| v.get(arg_idx).copied())
                .filter(|t| !matches!(t, AbsType::Bot | AbsType::Top))
                .unwrap_or(AbsType::Top);
            env.insert(plow, pt);
            arg_idx += 1;
        }
        checker.run_block(h, &h.body, &mut env, &ctx, &globals, flash_avm, skip_typed, true);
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

    #[test]
    fn whole_script_property_and_geometry_dataflow_catches_cross_handler_bugs() {
        let src = r#"{
            "handlers": [
                {
                    "movie": "TEST.DXR",
                    "name": "beginSprite",
                    "member": 7,
                    "cast": "Internal",
                    "script_type": "ScoreScript",
                    "parameters": ["me"],
                    "properties": ["pSprite", "pMember", "pLoc"],
                    "line": 1,
                    "body": [
                        {"op": "set", "line": 2, "target": ["variable", "psprite"],
                         "value": ["reference", "sprite", ["number", 5], null]},
                        {"op": "set", "line": 3, "target": ["variable", "pmember"],
                         "value": ["get", "member", ["variable", "psprite"]]},
                        {"op": "set", "line": 4, "target": ["variable", "ploc"],
                         "value": ["get", "loc", ["variable", "psprite"]]}
                    ]
                },
                {
                    "movie": "TEST.DXR",
                    "name": "exitFrame",
                    "member": 7,
                    "cast": "Internal",
                    "script_type": "ScoreScript",
                    "parameters": ["me"],
                    "properties": ["pSprite", "pMember", "pLoc"],
                    "line": 10,
                    "body": [
                        {"op": "set", "line": 11, "target": ["variable", "n"],
                         "value": ["get", "count", ["get", "chars", ["variable", "pmember"]]]},
                        {"op": "set", "line": 12, "target": ["variable", "cp"],
                         "value": ["method", "duplicate", ["variable", "ploc"], []]},
                        {"op": "set", "line": 13, "target": ["variable", "bad"],
                         "value": ["get", "bogusPointField", ["variable", "cp"]]},
                        {"op": "set", "line": 14, "target": ["get", "bogusMemberSetter", ["variable", "pmember"]],
                         "value": ["number", 1]}
                    ]
                }
            ]
        }"#;
        let program = Program::from_json(&parse_json(src).unwrap()).unwrap();
        let report = audit(
            &program,
            &json!({"movies": []}),
            Profile { version: 850, extended: true, full_engine: false },
        );
        let hits: Vec<(&str, i64, bool)> = report
            .findings
            .iter()
            .map(|f| (f.kind.as_str(), f.line, f.via_dataflow))
            .collect();
        // Line 11 (pMember.chars.count) and line 12 (pLoc.duplicate()) pass;
        // Line 13 (bogusPointField on duplicated Point) and line 14 (bogusMemberSetter
        // via pSprite -> pMember chain across handlers) are caught!
        assert_eq!(
            hits,
            vec![
                ("unknown_typed_property", 13, true),
                ("unknown_typed_setter", 14, true),
            ]
        );
    }

    #[test]
    fn wave2_catches_xtra_methods_list_methods_param_flow_and_unknown_xtra_calls() {
        let src = r#"{
            "handlers": [
                {
                    "movie": "TEST.DXR",
                    "name": "caller",
                    "member": 1,
                    "cast": "Internal",
                    "script_type": "MovieScript",
                    "parameters": [],
                    "properties": [],
                    "line": 1,
                    "body": [
                        {"op": "set", "line": 2, "target": ["variable", "fio"],
                         "value": ["call", "new", [["call", "xtra", [["string", "FileIO"]]]]]},
                        {"op": "call", "line": 3, "value": ["call", "openfile", [["variable", "fio"], ["string", "a.txt"], ["number", 0]]]},
                        {"op": "call", "line": 4, "value": ["call", "bogusfileio", [["variable", "fio"]]]},
                        {"op": "call", "line": 5, "value": ["method", "bogusdot", ["variable", "fio"], []]},
                        {"op": "set", "line": 6, "target": ["variable", "xs"], "value": ["list", []]},
                        {"op": "call", "line": 7, "value": ["method", "add", ["variable", "xs"], [["number", 1]]]},
                        {"op": "call", "line": 8, "value": ["method", "boguslistmeth", ["variable", "xs"], []]},
                        {"op": "call", "line": 9, "value": ["call", "baunimplementedxtra", [["number", 1]]]},
                        {"op": "call", "line": 10, "value": ["call", "inspectimage", [["get", "image", ["reference", "member", ["string", "bg"], null]]]]}
                    ]
                },
                {
                    "movie": "TEST.DXR",
                    "name": "inspectImage",
                    "member": 1,
                    "cast": "Internal",
                    "script_type": "MovieScript",
                    "parameters": ["img"],
                    "properties": [],
                    "line": 20,
                    "body": [
                        {"op": "call", "line": 21, "value": ["method", "bogusparamimgmethod", ["variable", "img"], []]}
                    ]
                }
            ]
        }"#;
        let program = Program::from_json(&parse_json(src).unwrap()).unwrap();
        let report = audit(
            &program,
            &json!({"movies": []}),
            Profile { version: 850, extended: true, full_engine: false },
        );
        let hits: Vec<(&str, i64)> = report
            .findings
            .iter()
            .map(|f| (f.kind.as_str(), f.line))
            .collect();
        assert_eq!(
            hits,
            vec![
                ("unknown_typed_method", 4),
                ("unknown_typed_method", 5),
                ("unknown_typed_method", 8),
                ("unknown_xtra_call", 9),
                ("unknown_typed_method", 21),
            ]
        );
    }
}
