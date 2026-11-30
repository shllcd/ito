use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use tyx::ir::{Break, Def, Schema, Shape, Ty};

use crate::error::IdlError;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Document {
    pub namespace: String,
    pub types: Vec<TypeDef>,
    pub services: Vec<ServiceDef>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TypeDef {
    pub def: Def,
    pub rename_all: Option<RenameAll>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RenameAll {
    ScreamingSnakeCase,
}

impl Document {
    #[must_use]
    pub fn schema(&self) -> Schema {
        Schema { types: self.types.iter().map(TypeDef::wire).collect() }
    }
}

impl TypeDef {
    fn wire(&self) -> Def {
        let mut def = self.def.clone();
        let Some(rename_all) = self.rename_all else { return def };
        let Shape::Enum { variants, .. } = &mut def.shape else { return def };
        for variant in variants {
            variant.name = rename_all.apply(&variant.name);
        }
        def
    }
}

impl RenameAll {
    #[must_use]
    pub fn from_name(case: &str) -> Option<Self> {
        match case {
            "SCREAMING_SNAKE_CASE" => Some(Self::ScreamingSnakeCase),
            _ => None,
        }
    }

    fn apply(self, name: &str) -> String {
        match self {
            Self::ScreamingSnakeCase => screaming_snake_case(name),
        }
    }
}

fn screaming_snake_case(name: &str) -> String {
    let mut out = String::with_capacity(name.len() + 4);
    let mut previous: Option<char> = None;
    for c in name.chars() {
        let starts_word = previous.is_some_and(|prev| prev.is_lowercase() || prev.is_ascii_digit());
        if c.is_uppercase() && starts_word {
            out.push('_');
        }
        out.extend(c.to_uppercase());
        previous = Some(c);
    }
    out
}

impl fmt::Display for RenameAll {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ScreamingSnakeCase => f.write_str("SCREAMING_SNAKE_CASE"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Annotation {
    pub name: String,
    pub args: Vec<AnnotationArg>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AnnotationArg {
    Ident(String),
    Number(u32),
    String(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServiceDef {
    pub name: String,
    pub annotations: Vec<Annotation>,
    pub methods: Vec<MethodDef>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MethodDef {
    pub name: String,
    pub ordinal: u16,
    pub request: Ty,
    pub response: Ty,
    pub cap_return: Option<String>,
    pub annotations: Vec<Annotation>,
}

impl MethodDef {
    #[must_use]
    pub fn has_annotation(&self, name: &str) -> bool {
        self.annotations.iter().any(|ann| ann.name == name)
    }

    #[must_use]
    pub fn is_idempotent(&self) -> bool {
        self.has_annotation("idempotent")
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BreakingChange {
    Schema(Break),
    ServiceRemoved { service: String },
    MethodRemoved { service: String, method: String },
    OrdinalChanged { service: String, method: String, old: u16, new: u16 },
    RequestChanged { service: String, method: String, old: String, new: String },
    ResponseChanged { service: String, method: String, old: String, new: String },
    CapReturnChanged { service: String, method: String, old: Option<String>, new: Option<String> },
    IdempotencyLost { service: String, method: String },
}

impl fmt::Display for BreakingChange {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Schema(change) => change.fmt(f),
            Self::ServiceRemoved { service } => write!(f, "service `{service}` was removed"),
            Self::MethodRemoved { service, method } => {
                write!(f, "method `{service}.{method}` was removed")
            }
            Self::OrdinalChanged { service, method, old, new } => {
                write!(f, "method `{service}.{method}` ordinal changed from @{old} to @{new}")
            }
            Self::RequestChanged { service, method, old, new } => {
                write!(f, "method `{service}.{method}` request changed from `{old}` to `{new}`")
            }
            Self::ResponseChanged { service, method, old, new } => {
                write!(f, "method `{service}.{method}` response changed from `{old}` to `{new}`")
            }
            Self::CapReturnChanged { service, method, old, new } => {
                write!(f, "method `{service}.{method}` capability return changed from {old:?} to {new:?}")
            }
            Self::IdempotencyLost { service, method } => {
                write!(f, "method `{service}.{method}` is no longer idempotent")
            }
        }
    }
}

impl Document {
    #[must_use]
    pub fn qualified_service_name(&self, service: &ServiceDef) -> String {
        if self.namespace.is_empty() {
            return service.name.clone();
        }
        format!("{}.{}", self.namespace, service.name)
    }

    pub fn resolve_and_validate(&mut self) -> Result<(), IdlError> {
        let services: BTreeSet<String> = self.services.iter().map(|svc| svc.name.clone()).collect();
        for service in &mut self.services {
            resolve_cap_returns(&services, &mut service.methods);
        }
        self.validate()
    }

    pub fn validate(&self) -> Result<(), IdlError> {
        for type_def in &self.types {
            let name = &type_def.def.name;
            if type_def.rename_all.is_some() && !matches!(type_def.def.shape, Shape::Enum { .. }) {
                let message = format!("type `{name}`: @rename_all renames enum variants");
                return Err(IdlError::Validation(message));
            }
        }
        let schema = self.schema();
        schema.validate()?;
        let types = type_arities(&schema);
        let services: NameSet<'_> = self.services.iter().map(|svc| svc.name.as_str()).collect();
        let checker = ServiceCheck { types, services };
        let mut seen_services = BTreeSet::new();

        for service in &self.services {
            if !seen_services.insert(service.name.as_str()) {
                return Err(IdlError::Validation(format!("service `{}` is defined twice", service.name)));
            }
            checker.check(service)?;
        }
        Ok(())
    }
}

type Arities<'a> = BTreeMap<&'a str, usize>;

fn resolve_cap_returns(services: &BTreeSet<String>, methods: &mut [MethodDef]) {
    for method in methods {
        let Ty::Named { name, args } = &method.response else {
            continue;
        };
        if args.is_empty() && services.contains(name) {
            method.cap_return = Some(name.clone());
            method.response = Ty::Unit;
        }
    }
}

fn type_arities(schema: &Schema) -> Arities<'_> {
    let mut map = BTreeMap::new();
    for def in &schema.types {
        map.insert(def.name.as_str(), def.params.len());
    }
    map
}

type NameSet<'a> = BTreeSet<&'a str>;

struct ServiceCheck<'a> {
    types: Arities<'a>,
    services: NameSet<'a>,
}

impl ServiceCheck<'_> {
    fn check(&self, svc_def: &ServiceDef) -> Result<(), IdlError> {
        let svc = svc_def.name.as_str();
        let mut method_names = BTreeSet::new();
        let mut ordinals = BTreeSet::new();
        for method in &svc_def.methods {
            let mname = method.name.as_str();
            if !method_names.insert(mname) {
                return Err(IdlError::Validation(format!("method `{svc}.{mname}` is defined twice")));
            }
            if !ordinals.insert(method.ordinal) {
                let ord = method.ordinal;
                return Err(IdlError::Validation(format!("method `{svc}.{mname}` reuses ordinal @{ord}")));
            }
            if let Some(cap) = &method.cap_return
                && !self.services.contains(cap.as_str())
            {
                let msg = format!("method `{svc}.{mname}` unknown service `{cap}`");
                return Err(IdlError::Validation(msg));
            }
            check_defined_ty(&self.types, &method.request, svc, mname)?;
            check_defined_ty(&self.types, &method.response, svc, mname)?;
        }
        Ok(())
    }
}

fn check_defined_ty(defined: &Arities<'_>, ty: &Ty, svc: &str, method: &str) -> Result<(), IdlError> {
    match ty {
        Ty::Named { name, args } => {
            let Some(&expected) = defined.get(name.as_str()) else {
                let msg = format!("method `{svc}.{method}` references unknown type `{name}`");
                return Err(IdlError::Validation(msg));
            };
            if args.len() != expected {
                let got = args.len();
                let msg = format!("type `{name}` expects {expected} type argument(s), got {got}");
                return Err(IdlError::Validation(msg));
            }
            for arg in args {
                check_defined_ty(defined, arg, svc, method)?;
            }
        }
        Ty::Option { of } | Ty::Seq { of } | Ty::Set { of } | Ty::Array { of, .. } => {
            check_defined_ty(defined, of, svc, method)?;
        }
        Ty::Map { key, value } => {
            check_defined_ty(defined, key, svc, method)?;
            check_defined_ty(defined, value, svc, method)?;
        }
        Ty::Tuple { of } => {
            for item in of {
                check_defined_ty(defined, item, svc, method)?;
            }
        }
        _ => {}
    }
    Ok(())
}

#[must_use]
pub fn compat(old: &Document, new: &Document) -> Vec<BreakingChange> {
    let schema_breaks = tyx::ir::compat(&old.schema(), &new.schema());
    let mut breaks: Vec<BreakingChange> = schema_breaks.into_iter().map(BreakingChange::Schema).collect();

    let mut new_services: BTreeMap<&str, &ServiceDef> = BTreeMap::new();
    for svc in &new.services {
        new_services.insert(svc.name.as_str(), svc);
    }

    for old_service in &old.services {
        let Some(new_service) = new_services.get(old_service.name.as_str()) else {
            breaks.push(BreakingChange::ServiceRemoved { service: old_service.name.clone() });
            continue;
        };
        old_service.diff(new_service, &mut breaks);
    }
    breaks
}

impl ServiceDef {
    fn diff(&self, after: &Self, breaks: &mut Vec<BreakingChange>) {
        let mut after_methods: BTreeMap<&str, &MethodDef> = BTreeMap::new();
        for method in &after.methods {
            after_methods.insert(method.name.as_str(), method);
        }

        for before_method in &self.methods {
            let Some(after_method) = after_methods.get(before_method.name.as_str()) else {
                let service = self.name.clone();
                let method = before_method.name.clone();
                breaks.push(BreakingChange::MethodRemoved { service, method });
                continue;
            };
            check_method(&self.name, before_method, after_method, breaks);
        }
    }
}

fn check_method(service: &str, old: &MethodDef, new: &MethodDef, breaks: &mut Vec<BreakingChange>) {
    if old.ordinal != new.ordinal {
        breaks.push(BreakingChange::OrdinalChanged {
            service: service.to_owned(),
            method: old.name.clone(),
            old: old.ordinal,
            new: new.ordinal,
        });
    }

    if old.request != new.request {
        breaks.push(BreakingChange::RequestChanged {
            service: service.to_owned(),
            method: old.name.clone(),
            old: old.request.to_string(),
            new: new.request.to_string(),
        });
    }

    if old.response != new.response {
        breaks.push(BreakingChange::ResponseChanged {
            service: service.to_owned(),
            method: old.name.clone(),
            old: old.response.to_string(),
            new: new.response.to_string(),
        });
    }

    if old.cap_return != new.cap_return {
        breaks.push(BreakingChange::CapReturnChanged {
            service: service.to_owned(),
            method: old.name.clone(),
            old: old.cap_return.clone(),
            new: new.cap_return.clone(),
        });
    }

    if old.is_idempotent() && !new.is_idempotent() {
        let service = service.to_owned();
        let method = old.name.clone();
        breaks.push(BreakingChange::IdempotencyLost { service, method });
    }
}
