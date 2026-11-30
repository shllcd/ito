use std::collections::BTreeMap;
use std::fmt::Write as _;

use ito_idl::ir::{Field, Fields, Payload, Shape, Ty, Variant, variant_indexes};
use ito_idl::{Document, MethodDef, ServiceDef, TypeDef};

use crate::error::BuildError;

fn is_keyword(word: &str) -> bool {
    matches!(
        word,
        "abstract"
            | "as"
            | "async"
            | "await"
            | "become"
            | "box"
            | "break"
            | "const"
            | "continue"
            | "crate"
            | "do"
            | "dyn"
            | "else"
            | "enum"
            | "extern"
            | "false"
            | "final"
            | "fn"
            | "for"
            | "gen"
            | "if"
            | "impl"
            | "in"
            | "let"
            | "loop"
            | "macro"
            | "match"
            | "mod"
            | "move"
            | "mut"
            | "override"
            | "priv"
            | "pub"
            | "ref"
            | "return"
            | "self"
            | "Self"
            | "static"
            | "struct"
            | "super"
            | "trait"
            | "true"
            | "try"
            | "type"
            | "typeof"
            | "union"
            | "unsafe"
            | "unsized"
            | "use"
            | "virtual"
            | "where"
            | "while"
            | "yield"
    )
}

struct Emit<'a> {
    out: String,
    krate: &'a str,
}

pub fn render(doc: &Document, krate: &str) -> Result<String, BuildError> {
    render_many(std::slice::from_ref(doc), krate)
}

pub fn render_many(docs: &[Document], krate: &str) -> Result<String, BuildError> {
    let mut emit = Emit { out: String::new(), krate };
    for type_def in collect_defs(docs)? {
        emit.def(type_def)?;
    }
    for doc in docs {
        for service in &doc.services {
            emit.service(doc, service)?;
        }
    }
    Ok(emit.out)
}

fn collect_defs(docs: &[Document]) -> Result<Vec<&TypeDef>, BuildError> {
    let mut seen: BTreeMap<&str, &TypeDef> = BTreeMap::new();
    let mut defs = Vec::new();
    for type_def in docs.iter().flat_map(|doc| &doc.types) {
        let name = type_def.def.name.as_str();
        if let Some(prev) = seen.insert(name, type_def) {
            if prev != type_def {
                return Err(BuildError::Codegen(format!("conflicting definition for `{name}`")));
            }
            continue;
        }
        defs.push(type_def);
    }
    Ok(defs)
}

struct FieldStyle {
    indent: usize,
    is_pub: bool,
}

impl Emit<'_> {
    fn line(&mut self, text: impl std::fmt::Display) {
        let _ = writeln!(self.out, "{text}");
    }

    fn blank(&mut self) {
        self.out.push('\n');
    }

    fn def(&mut self, type_def: &TypeDef) -> Result<(), BuildError> {
        let def = &type_def.def;
        let name = ident(&def.name)?;
        let params: Vec<String> = def.params.iter().map(|p| ident(p)).collect::<Result<_, _>>()?;
        let type_params = generics(&params);
        match &def.shape {
            Shape::Newtype { ty } => {
                self.derives(false);
                let inner = ty_expr(ty, &params, self.krate)?;
                self.line(format!("pub struct {name}{type_params}(pub {inner});"));
            }
            Shape::Struct { fields: Fields::Named(fields) } => {
                self.derives(false);
                self.line(format!("pub struct {name}{type_params} {{"));
                let style = FieldStyle { indent: 4, is_pub: true };
                for field in fields {
                    self.field(field, &params, &style)?;
                }
                self.line("}");
            }
            Shape::Struct { fields: Fields::Tuple(fields) } => {
                self.derives(false);
                let items = self.tuple_items(fields, &params, "pub ")?;
                self.line(format!("pub struct {name}{type_params}({items});"));
            }
            Shape::Enum { variants, .. } => self.enum_def(&name, variants, type_def)?,
        }
        self.blank();
        Ok(())
    }

    fn enum_def(&mut self, name: &str, variants: &[Variant], type_def: &TypeDef) -> Result<(), BuildError> {
        let params: Vec<String> = type_def.def.params.iter().map(|p| ident(p)).collect::<Result<_, _>>()?;
        let type_params = generics(&params);
        let all_unit = variants.iter().all(|variant| matches!(variant.payload, Payload::Unit));
        let pinned = variants.iter().any(|variant| variant.index.is_some());
        let indexes: Vec<u32> = variant_indexes(variants.iter().map(|variant| variant.index)).collect();

        self.derives(all_unit && params.is_empty());
        if let Some(rename_all) = type_def.rename_all {
            self.line(format!("#[tyx(rename_all = \"{rename_all}\")]"));
        }
        if all_unit && pinned {
            self.line("#[repr(u32)]");
        }
        self.line(format!("pub enum {name}{type_params} {{"));
        for (pos, variant) in variants.iter().enumerate() {
            let disc = if all_unit && pinned { format!(" = {}", indexes[pos]) } else { String::new() };
            self.variant(variant, &params, &disc)?;
        }
        self.line("}");
        Ok(())
    }

    fn variant(&mut self, variant: &Variant, params: &[String], disc: &str) -> Result<(), BuildError> {
        let name = ident(&variant.name)?;
        match &variant.payload {
            Payload::Unit => self.line(format!("    {name}{disc},")),
            Payload::Newtype { ty } => {
                let inner = ty_expr(ty, params, self.krate)?;
                self.line(format!("    {name}({inner}),"));
            }
            Payload::Fields { fields: Fields::Named(fields) } => {
                self.line(format!("    {name} {{"));
                let style = FieldStyle { indent: 8, is_pub: false };
                for field in fields {
                    self.field(field, params, &style)?;
                }
                self.line("    },");
            }
            Payload::Fields { fields: Fields::Tuple(fields) } => {
                let items = self.tuple_items(fields, params, "")?;
                self.line(format!("    {name}({items}),"));
            }
        }
        Ok(())
    }

    fn tuple_items(&self, fields: &[Field], params: &[String], vis: &str) -> Result<String, BuildError> {
        let mut items = Vec::with_capacity(fields.len());
        for field in fields {
            let ty = field_ty(field, params, self.krate)?;
            items.push(format!("{vis}{ty}"));
        }
        Ok(items.join(", "))
    }

    fn derives(&mut self, is_copy: bool) {
        let copy = if is_copy { ", Copy, Eq" } else { "" };
        let krate = self.krate;
        self.line(format!("#[derive(Debug, Clone{copy}, PartialEq, {krate}::tyx::Type)]"));
        self.line(format!("#[tyx(crate = {krate}::tyx)]"));
    }

    fn field(&mut self, field: &Field, params: &[String], style: &FieldStyle) -> Result<(), BuildError> {
        let pad = " ".repeat(style.indent);
        if field.default && !field.optional {
            self.line(format!("{pad}#[tyx(default)]"));
        }
        let name = ident(&field.name)?;
        let vis = if style.is_pub { "pub " } else { "" };
        let ty = field_ty(field, params, self.krate)?;
        self.line(format!("{pad}{vis}{name}: {ty},"));
        Ok(())
    }

    fn service(&mut self, doc: &Document, service: &ServiceDef) -> Result<(), BuildError> {
        let base = ident(&service.name)?;
        let qualified = doc.qualified_service_name(service);
        let const_name = format!("{}_SERVICE", snake(&service.name).to_ascii_uppercase());

        self.line(format!("pub const {const_name}: &str = {qualified:?};"));
        self.blank();

        self.service_trait(&base, &service.methods)?;
        self.server_struct(&base, &const_name)?;
        self.server_impl(&base, &const_name, &service.methods)?;
        self.client_struct(&base)?;
        self.client_impl(&base, &const_name, &service.methods)?;
        Ok(())
    }

    fn service_trait(&mut self, base: &str, methods: &[MethodDef]) -> Result<(), BuildError> {
        let krate = self.krate;
        self.line(format!("pub trait {base}Service: Send + Sync + 'static {{"));
        for method in methods {
            let fn_name = ident(&snake(&method.name))?;
            let req_ty = ty_expr(&method.request, &[], krate)?;
            let res_ty = match method.cap_return {
                Some(_) => format!("{krate}::Capability"),
                None => ty_expr(&method.response, &[], krate)?,
            };
            let ret = format!("::core::result::Result<{res_ty}, {krate}::RpcError>");
            self.line(format!("    fn {fn_name}(&self, cx: &mut {krate}::Cx, req: {req_ty})"));
            self.line(format!("        -> impl ::core::future::Future<Output = {ret}> + Send;"));
        }
        self.line("}");
        self.blank();
        Ok(())
    }

    fn server_struct(&mut self, base: &str, svc: &str) -> Result<(), BuildError> {
        let krate = self.krate;
        let name = format!("{base}Server");
        self.line("#[derive(Debug)]");
        self.line(format!("pub struct {name}<T> {{ inner: ::std::sync::Arc<T> }}"));
        self.blank();

        self.line(format!("impl<T> {krate}::Routable for {name}<T> {{"));
        self.line(format!("    const NAME: &'static str = {svc};"));
        self.line("}");
        self.blank();

        self.line(format!("impl<T> Clone for {name}<T> {{"));
        self.line("    fn clone(&self) -> Self {");
        self.line("        Self { inner: ::std::sync::Arc::clone(&self.inner) }");
        self.line("    }");
        self.line("}");
        self.blank();

        self.line(format!("impl<T> {name}<T> {{"));
        self.line("    #[must_use]");
        self.line("    pub fn new(inner: T) -> Self { Self { inner: ::std::sync::Arc::new(inner) } }");
        self.line("    #[must_use]");
        self.line("    pub fn from_arc(inner: ::std::sync::Arc<T>) -> Self { Self { inner } }");
        self.line("}");
        self.blank();
        Ok(())
    }

    fn server_impl(&mut self, base: &str, svc: &str, methods: &[MethodDef]) -> Result<(), BuildError> {
        let krate = self.krate;
        let err_fn = format!("{krate}::RpcError::not_found");
        self.line(format!("impl<T: {base}Service> {krate}::Service<{krate}::Cx, {krate}::Request>"));
        self.line(format!("    for {base}Server<T>"));
        self.line("{");
        self.line(format!("    type Response = {krate}::Response;"));
        self.line(format!("    type Error = {krate}::RpcError;"));

        self.line(format!("    async fn call(&self, cx: &mut {krate}::Cx, req: {krate}::Request)"));
        self.line("        -> ::core::result::Result<Self::Response, Self::Error>");
        self.line("    {");

        self.line(format!("        if let {krate}::Target::Cap(cap_id) = req.target {{"));
        self.line("            let cap = cx.caps().get(cap_id).ok_or_else(|| {");
        self.line("                let msg = ::std::format!(\"unknown capability {}\", cap_id.0);");
        self.line(format!("                {err_fn}(msg)"));
        self.line("            })?;");
        self.line("            let mut sub_req = req;");
        self.line(format!("            sub_req.target = {krate}::Target::service(\"\");"));
        self.line("            return cap.call(cx, sub_req).await;");
        self.line("        }");

        self.line(format!("        if let {krate}::Target::Service(ref name) = req.target"));
        self.line(format!("            && !name.is_empty() && name != {svc}"));
        self.line("        {");
        self.line("            let msg = ::std::format!(\"unknown service `{name}`\");");
        self.line(format!("            return ::core::result::Result::Err({err_fn}(msg));"));
        self.line("        }");

        self.line("        let ordinal = match req.method_id {");
        self.line("            ::core::option::Option::Some(id) => ::core::option::Option::Some(id),");
        self.line("            ::core::option::Option::None => match req.method.as_str() {");
        for method in methods {
            let mname = &method.name;
            let ord = method.ordinal;
            self.line(format!("                {mname:?} => ::core::option::Option::Some({ord}),"));
        }
        self.line("                _ => ::core::option::Option::None,");
        self.line("            },");
        self.line("        };");

        self.line("        match ordinal {");
        for method in methods {
            self.server_arm(svc, method)?;
        }
        self.line("            _ => {");
        self.line("                let msg = ::std::format!(\"unknown method `{}`\", req.method);");
        self.line(format!("                ::core::result::Result::Err({err_fn}(msg))"));
        self.line("            }");
        self.line("        }");
        self.line("    }");
        self.line("}");
        self.blank();
        Ok(())
    }

    fn server_arm(&mut self, svc: &str, method: &MethodDef) -> Result<(), BuildError> {
        let krate = self.krate;
        let fn_name = ident(&snake(&method.name))?;
        let req_ty = ty_expr(&method.request, &[], krate)?;
        let name = &method.name;
        let ord = method.ordinal;
        let idem = method.is_idempotent();

        self.line(format!("            ::core::option::Option::Some({ord}) => {{"));
        self.line(format!("                cx.set_target({svc}, {name:?}, {idem});"));
        let decode = format!("{krate}::decode::<{req_ty}>(&req.payload)?");
        let arg = if method.request == Ty::Unit {
            self.line(format!("                {decode};"));
            "()"
        } else {
            self.line(format!("                let input = {decode};"));
            "input"
        };

        if method.cap_return.is_some() {
            self.line(format!("                let cap = self.inner.{fn_name}(cx, {arg}).await?;"));
            self.line(format!("                {krate}::encode_cap_response(cx, cap)"));
        } else {
            let none = "::core::option::Option::None";
            let resp = format!("{krate}::Response {{ meta, payload, exported_cap: {none} }}");
            self.line(format!("                let output = self.inner.{fn_name}(cx, {arg}).await?;"));
            self.line(format!("                let payload = {krate}::encode(&output);"));
            self.line("                let meta = cx.meta().clone();");
            self.line(format!("                ::core::result::Result::Ok({resp})"));
        }
        self.line("            }");
        Ok(())
    }

    fn client_struct(&mut self, base: &str) -> Result<(), BuildError> {
        let name = format!("{base}Client");
        self.line("#[derive(Debug, Clone)]");
        self.line(format!("pub struct {name}<S> {{ service: S }}"));
        self.blank();

        self.line(format!("impl<S> {name}<S> {{"));
        self.line("    #[must_use]");
        self.line("    pub fn new(service: S) -> Self { Self { service } }");
        self.line("    #[must_use]");
        self.line("    pub fn inner(&self) -> &S { &self.service }");
        self.line("    #[must_use]");
        self.line("    pub fn into_inner(self) -> S { self.service }");
        self.line("}");
        self.blank();
        Ok(())
    }

    fn client_impl(&mut self, base: &str, svc: &str, methods: &[MethodDef]) -> Result<(), BuildError> {
        let krate = self.krate;
        self.line(format!("impl<S> {base}Client<S>"));
        self.line("where");
        self.line(format!("    S: {krate}::Service<{krate}::Cx, {krate}::Request,"));
        self.line(format!("        Response = {krate}::Response, Error = {krate}::RpcError>,"));
        self.line("{");
        for method in methods {
            self.client_method(svc, method)?;
            if method.cap_return.is_some() {
                self.client_pipelined_method(svc, method)?;
            }
        }
        self.line("}");
        self.blank();
        Ok(())
    }

    fn client_method(&mut self, svc: &str, method: &MethodDef) -> Result<(), BuildError> {
        let krate = self.krate;
        let fn_name = ident(&snake(&method.name))?;
        let req_ty = ty_expr(&method.request, &[], krate)?;
        let name = &method.name;
        let ord = method.ordinal;
        let idem = method.is_idempotent();

        if let Some(cap_svc) = &method.cap_return {
            let cap_client = format!("{}Client", ident(cap_svc)?);
            let ret = format!("{cap_client}<{krate}::CapProxy<S>>");
            self.line(format!("    pub async fn {fn_name}(&self, cx: &mut {krate}::Cx, req: {req_ty})"));
            self.line(format!("        -> ::core::result::Result<{ret}, {krate}::RpcError>"));
            self.line("    where");
            self.line("        S: ::core::clone::Clone,");
            self.line("    {");
            self.emit_request_build(svc, name, ord, idem);
            self.line("        let response = self.service.call(cx, frame).await?;");
            self.line(format!("        let cap_id = {krate}::decode_cap_response(&response)?;"));
            let new_proxy = format!("{krate}::CapProxy::new(self.service.clone(), cap_id)");
            self.line(format!("        let proxy = {new_proxy};"));
            self.line(format!("        ::core::result::Result::Ok({cap_client}::new(proxy))"));
            self.line("    }");
            return Ok(());
        }

        let res_ty = ty_expr(&method.response, &[], krate)?;
        self.line(format!("    pub async fn {fn_name}(&self, cx: &mut {krate}::Cx, req: {req_ty})"));
        self.line(format!("        -> ::core::result::Result<{res_ty}, {krate}::RpcError>"));
        self.line("    {");
        self.emit_request_build(svc, name, ord, idem);
        self.line("        let response = self.service.call(cx, frame).await?;");
        self.line(format!("        {krate}::decode::<{res_ty}>(&response.payload)"));
        self.line("    }");
        Ok(())
    }

    fn client_pipelined_method(&mut self, svc: &str, method: &MethodDef) -> Result<(), BuildError> {
        let Some(cap_svc) = &method.cap_return else {
            return Ok(());
        };
        let krate = self.krate;
        let fn_name = ident(&format!("{}_pipelined", snake(&method.name)))?;
        let req_ty = ty_expr(&method.request, &[], krate)?;
        let cap_client = format!("{}Client", ident(cap_svc)?);
        let ret = format!("({krate}::PipelineWaiter, {cap_client}<{krate}::PipelineProxy<S>>)");
        let name = &method.name;
        let ord = method.ordinal;
        let idem = method.is_idempotent();

        self.line(format!("    pub fn {fn_name}(&self, cx: &mut {krate}::Cx, req: {req_ty})"));
        self.line(format!("        -> ::core::result::Result<{ret}, {krate}::RpcError>"));
        self.line("    where");
        self.line(format!("        S: {krate}::Pipeliner,"));
        self.line("    {");
        self.emit_request_build(svc, name, ord, idem);
        self.line("        let (call_id, waiter) = self.service.start_pipeline(cx, frame)?;");
        let new_proxy = format!("{krate}::PipelineProxy::new(self.service.clone(), call_id)");
        self.line(format!("        let proxy = {new_proxy};"));
        self.line(format!("        ::core::result::Result::Ok((waiter, {cap_client}::new(proxy)))"));
        self.line("    }");
        Ok(())
    }

    fn emit_request_build(&mut self, svc: &str, name: &str, ord: u16, idem: bool) {
        let krate = self.krate;
        self.line(format!("        cx.set_target({svc}, {name:?}, {idem});"));
        self.line(format!("        let payload = {krate}::encode(&req);"));
        self.line(format!("        let frame = {krate}::Request {{"));
        self.line(format!("            target: {krate}::Target::service({svc}),"));
        self.line(format!("            method: {name:?}.to_owned(),"));
        self.line(format!("            method_id: ::core::option::Option::Some({ord}),"));
        self.line("            meta: cx.meta().clone(),");
        self.line("            payload,");
        self.line("        };");
    }
}

fn generics(params: &[String]) -> String {
    if params.is_empty() { String::new() } else { format!("<{}>", params.join(", ")) }
}

fn field_ty(field: &Field, params: &[String], krate: &str) -> Result<String, BuildError> {
    let ty = ty_expr(&field.ty, params, krate)?;
    Ok(if field.optional { format!("::core::option::Option<{ty}>") } else { ty })
}

fn primitive_ty(ty: &Ty) -> Option<&'static str> {
    match ty {
        Ty::Unit => Some("()"),
        Ty::Bool => Some("bool"),
        Ty::U8 => Some("u8"),
        Ty::U16 => Some("u16"),
        Ty::U32 => Some("u32"),
        Ty::U64 => Some("u64"),
        Ty::I8 => Some("i8"),
        Ty::I16 => Some("i16"),
        Ty::I32 => Some("i32"),
        Ty::I64 => Some("i64"),
        Ty::F32 => Some("f32"),
        Ty::F64 => Some("f64"),
        Ty::Str => Some("::std::string::String"),
        Ty::Bytes => Some("::std::vec::Vec<u8>"),
        _ => None,
    }
}

fn ty_expr(ty: &Ty, params: &[String], krate: &str) -> Result<String, BuildError> {
    if let Some(prim) = primitive_ty(ty) {
        return Ok(prim.to_owned());
    }
    match ty {
        Ty::Uuid => Ok(format!("{krate}::Uuid")),
        Ty::Timestamp => Ok(format!("{krate}::Timestamp")),
        Ty::Json => Ok(format!("{krate}::tyx::Json")),
        Ty::Option { of } => wrap_ty("::core::option::Option", of, params, krate),
        Ty::Seq { of } => wrap_ty("::std::vec::Vec", of, params, krate),
        Ty::Set { of } => wrap_ty("::std::collections::BTreeSet", of, params, krate),
        Ty::Map { key, value } => map_expr(key, value, params, krate),
        Ty::Array { of, len } => {
            let inner = ty_expr(of, params, krate)?;
            Ok(format!("[{inner}; {len}]"))
        }
        Ty::Tuple { of } => tuple_expr(of, params, krate),
        Ty::Named { name, args } => named_expr(name, args, params, krate),
        Ty::Param { index } => {
            let Some(param) = params.get(*index) else {
                return Err(BuildError::Codegen(format!("missing type parameter ${index}")));
            };
            Ok(param.clone())
        }
        _ => Err(BuildError::Codegen(format!("unsupported type `{ty}`"))),
    }
}

fn wrap_ty(container: &str, of: &Ty, params: &[String], krate: &str) -> Result<String, BuildError> {
    let inner = ty_expr(of, params, krate)?;
    Ok(format!("{container}<{inner}>"))
}

fn map_expr(key: &Ty, value: &Ty, params: &[String], krate: &str) -> Result<String, BuildError> {
    let key_ty = ty_expr(key, params, krate)?;
    let val_ty = ty_expr(value, params, krate)?;
    Ok(format!("::std::collections::BTreeMap<{key_ty}, {val_ty}>"))
}

fn named_expr(name: &str, args: &[Ty], params: &[String], krate: &str) -> Result<String, BuildError> {
    let base = ident(name)?;
    if args.is_empty() {
        return Ok(base);
    }
    let rendered = args.iter().map(|arg| ty_expr(arg, params, krate)).collect::<Result<Vec<_>, _>>()?;
    Ok(format!("{base}<{}>", rendered.join(", ")))
}

fn tuple_expr(items: &[Ty], params: &[String], krate: &str) -> Result<String, BuildError> {
    if items.is_empty() {
        return Ok("()".to_owned());
    }
    let rendered = items.iter().map(|item| ty_expr(item, params, krate)).collect::<Result<Vec<_>, _>>()?;
    if rendered.len() == 1 {
        return Ok(format!("({},)", rendered[0]));
    }
    Ok(format!("({})", rendered.join(", ")))
}

fn ident(name: &str) -> Result<String, BuildError> {
    let Some(first) = name.chars().next() else {
        return Err(BuildError::Codegen("empty identifier".to_owned()));
    };
    let is_valid_start = first == '_' || first.is_alphabetic();
    let is_valid_body = name.chars().all(|ch| ch == '_' || ch.is_alphanumeric());
    if !is_valid_start || !is_valid_body {
        return Err(BuildError::Codegen(format!("`{name}` is not a valid Rust identifier")));
    }
    if name == "_" || matches!(name, "crate" | "self" | "Self" | "super") {
        return Err(BuildError::Codegen(format!("`{name}` cannot be used as an identifier")));
    }
    Ok(if is_keyword(name) { format!("r#{name}") } else { name.to_owned() })
}

fn snake(name: &str) -> String {
    let chars: Vec<char> = name.chars().collect();
    let mut out = String::new();
    for (index, &ch) in chars.iter().enumerate() {
        if ch == '_' || !ch.is_alphanumeric() {
            if !out.is_empty() && !out.ends_with('_') {
                out.push('_');
            }
            continue;
        }
        if ch.is_uppercase() && is_word_boundary(&chars, index) && !out.is_empty() && !out.ends_with('_') {
            out.push('_');
        }
        out.extend(ch.to_lowercase());
    }
    out.trim_matches('_').to_owned()
}

fn is_word_boundary(chars: &[char], index: usize) -> bool {
    let Some(prev) = index.checked_sub(1).map(|pos| chars[pos]) else {
        return false;
    };
    let next = chars.get(index + 1).copied();
    let from_lower = prev.is_lowercase() || prev.is_ascii_digit();
    let from_acronym = prev.is_uppercase() && next.is_some_and(char::is_lowercase);
    from_lower || from_acronym
}
