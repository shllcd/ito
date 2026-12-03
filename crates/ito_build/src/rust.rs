use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

use ito_idl::ir::{Def, Field, Fields, Payload, Shape, Ty, Variant, variant_indexes};
use ito_idl::{Document, MethodDef, ServiceDef, TypeDef};

use crate::error::Error;

const JSON: bool = cfg!(feature = "json");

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

struct Ctx<'a> {
    krate: &'a str,
    borrowed: &'a BTreeSet<String>,
}

struct Emit<'a> {
    out: String,
    ctx: Ctx<'a>,
}

pub fn render(doc: &Document, krate: &str) -> Result<String, Error> {
    render_many(std::slice::from_ref(doc), krate)
}

pub fn render_many(docs: &[Document], krate: &str) -> Result<String, Error> {
    let defs = collect_defs(docs)?;
    let borrowed = borrowing(&defs);
    let mut emit = Emit { out: String::new(), ctx: Ctx { krate, borrowed: &borrowed } };
    emit.prelude();
    for type_def in &defs {
        emit.def(type_def)?;
    }
    for type_def in &defs {
        emit.owned_impl(&type_def.def)?;
    }
    for doc in docs {
        for service in &doc.services {
            emit.service(doc, service)?;
        }
    }
    Ok(emit.out)
}

fn collect_defs(docs: &[Document]) -> Result<Vec<&TypeDef>, Error> {
    let mut seen: BTreeMap<&str, &TypeDef> = BTreeMap::new();
    let mut defs = Vec::new();
    for type_def in docs.iter().flat_map(|doc| &doc.types) {
        let name = type_def.def.name.as_str();
        if let Some(prev) = seen.insert(name, type_def) {
            if prev != type_def {
                return Err(Error::Codegen(format!("conflicting definition for `{name}`")));
            }
            continue;
        }
        defs.push(type_def);
    }
    Ok(defs)
}

fn borrowing(defs: &[&TypeDef]) -> BTreeSet<String> {
    let mut borrowed = BTreeSet::new();
    loop {
        let mut grew = false;
        for def in defs {
            if borrowed.contains(&def.def.name) {
                continue;
            }
            if shape_borrows(&def.def.shape, &borrowed) {
                borrowed.insert(def.def.name.clone());
                grew = true;
            }
        }
        if !grew {
            return borrowed;
        }
    }
}

fn shape_borrows(shape: &Shape, borrowed: &BTreeSet<String>) -> bool {
    match shape {
        Shape::Newtype { ty } => ty_borrows(ty, borrowed),
        Shape::Struct { fields } => fields.as_slice().iter().any(|field| ty_borrows(&field.ty, borrowed)),
        Shape::Enum { variants, .. } => variants.iter().any(|variant| match &variant.payload {
            Payload::Unit => false,
            Payload::Newtype { ty } => ty_borrows(ty, borrowed),
            Payload::Fields { fields } => fields.as_slice().iter().any(|field| ty_borrows(&field.ty, borrowed)),
        }),
    }
}

fn ty_borrows(ty: &Ty, borrowed: &BTreeSet<String>) -> bool {
    match ty {
        Ty::Str | Ty::Bytes => true,
        Ty::Option { of } | Ty::Seq { of } | Ty::Set { of } | Ty::Array { of, .. } => ty_borrows(of, borrowed),
        Ty::Map { key, value } => ty_borrows(key, borrowed) || ty_borrows(value, borrowed),
        Ty::Tuple { of } => of.iter().any(|item| ty_borrows(item, borrowed)),
        Ty::Named { name, args } => borrowed.contains(name) || args.iter().any(|arg| ty_borrows(arg, borrowed)),
        _ => false,
    }
}

struct FieldStyle {
    indent: usize,
    is_pub: bool,
}

struct MethodTypes {
    req: String,
    res: String,
    generics: String,
    borrows_req: bool,
    borrows_res: bool,
}

impl Ctx<'_> {
    fn lifetime(&self, def: &Def) -> Option<&'static str> {
        self.borrowed.contains(&def.name).then_some("'a")
    }

    fn generics(&self, lifetime: Option<&str>, params: &[String]) -> String {
        let mut parts: Vec<String> = Vec::new();
        if let Some(lifetime) = lifetime {
            parts.push(lifetime.to_owned());
        }
        parts.extend(params.iter().cloned());
        if parts.is_empty() { String::new() } else { format!("<{}>", parts.join(", ")) }
    }

    fn ty(&self, ty: &Ty, params: &[String], lifetime: Option<&str>) -> Result<String, Error> {
        match ty {
            Ty::Unit => Ok("()".to_owned()),
            Ty::Bool => Ok("bool".to_owned()),
            Ty::U8 => Ok("u8".to_owned()),
            Ty::U16 => Ok("u16".to_owned()),
            Ty::U32 => Ok("u32".to_owned()),
            Ty::U64 => Ok("u64".to_owned()),
            Ty::I8 => Ok("i8".to_owned()),
            Ty::I16 => Ok("i16".to_owned()),
            Ty::I32 => Ok("i32".to_owned()),
            Ty::I64 => Ok("i64".to_owned()),
            Ty::F32 => Ok("f32".to_owned()),
            Ty::F64 => Ok("f64".to_owned()),
            Ty::Str => Ok(match lifetime {
                Some(lifetime) => format!("::std::borrow::Cow<{lifetime}, str>"),
                None => "::std::string::String".to_owned(),
            }),
            Ty::Bytes => Ok(match lifetime {
                Some(lifetime) => format!("::std::borrow::Cow<{lifetime}, [u8]>"),
                None => "::std::vec::Vec<u8>".to_owned(),
            }),
            Ty::Uuid => Ok(format!("{}::Uuid", self.krate)),
            Ty::Timestamp => Ok(format!("{}::Timestamp", self.krate)),
            Ty::Json => {
                let krate = self.krate;
                Ok(if JSON { format!("{krate}::Json") } else { format!("{krate}::tyx::Json") })
            }
            Ty::Option { of } => self.wrap("::core::option::Option", of, params, lifetime),
            Ty::Seq { of } => self.wrap("::std::vec::Vec", of, params, lifetime),
            Ty::Set { of } => self.wrap("::std::collections::BTreeSet", of, params, lifetime),
            Ty::Map { key, value } => {
                let key = self.ty(key, params, lifetime)?;
                let value = self.ty(value, params, lifetime)?;
                Ok(format!("::std::collections::BTreeMap<{key}, {value}>"))
            }
            Ty::Array { of, len } => {
                let inner = self.ty(of, params, lifetime)?;
                Ok(format!("[{inner}; {len}]"))
            }
            Ty::Tuple { of } => {
                let items: Vec<String> = of.iter().map(|item| self.ty(item, params, lifetime)).collect::<Result<_, _>>()?;
                Ok(match items.len() {
                    0 => "()".to_owned(),
                    1 => format!("({},)", items[0]),
                    _ => format!("({})", items.join(", ")),
                })
            }
            Ty::Named { name, args } => {
                let base = ident(name)?;
                let mut rendered: Vec<String> = Vec::new();
                if self.borrowed.contains(name) {
                    let lifetime = lifetime.ok_or_else(|| Error::Codegen(format!("`{name}` borrows but no lifetime is in scope")))?;
                    rendered.push(lifetime.to_owned());
                }
                for arg in args {
                    rendered.push(self.ty(arg, params, lifetime)?);
                }
                Ok(if rendered.is_empty() { base } else { format!("{base}<{}>", rendered.join(", ")) })
            }
            Ty::Param { index } => {
                let Some(param) = params.get(*index) else {
                    return Err(Error::Codegen(format!("missing type parameter ${index}")));
                };
                Ok(param.clone())
            }
        }
    }

    fn wrap(&self, container: &str, of: &Ty, params: &[String], lifetime: Option<&str>) -> Result<String, Error> {
        let inner = self.ty(of, params, lifetime)?;
        Ok(format!("{container}<{inner}>"))
    }

    fn field_ty(&self, field: &Field, params: &[String], lifetime: Option<&str>) -> Result<String, Error> {
        let ty = self.ty(&field.ty, params, lifetime)?;
        Ok(if field.optional { format!("::core::option::Option<{ty}>") } else { ty })
    }

    fn needs_owned(&self, ty: &Ty) -> bool {
        match ty {
            Ty::Str | Ty::Bytes => true,
            Ty::Option { of } | Ty::Seq { of } | Ty::Set { of } | Ty::Array { of, .. } => self.needs_owned(of),
            Ty::Map { key, value } => self.needs_owned(key) || self.needs_owned(value),
            Ty::Tuple { of } => of.iter().any(|item| self.needs_owned(item)),
            Ty::Named { name, args } => self.borrowed.contains(name) || args.iter().any(|arg| self.needs_owned(arg)),
            Ty::Param { .. } => true,
            _ => false,
        }
    }

    fn owned_expr(&self, ty: &Ty, expr: &str) -> String {
        if !self.needs_owned(ty) {
            return expr.to_owned();
        }
        match ty {
            Ty::Str | Ty::Bytes | Ty::Param { .. } | Ty::Named { .. } => format!("IntoOwned::into_owned({expr})"),
            Ty::Option { of } => format!("{expr}.map(|value| {})", self.owned_expr(of, "value")),
            Ty::Seq { of } | Ty::Set { of } => format!("{expr}.into_iter().map(|value| {}).collect()", self.owned_expr(of, "value")),
            Ty::Array { of, .. } => format!("{expr}.map(|value| {})", self.owned_expr(of, "value")),
            Ty::Map { key, value } => format!(
                "{expr}.into_iter().map(|(key, value)| ({}, {})).collect()",
                self.owned_expr(key, "key"),
                self.owned_expr(value, "value")
            ),
            Ty::Tuple { of } => {
                let items: Vec<String> =
                    of.iter().enumerate().map(|(index, item)| self.owned_expr(item, &format!("{expr}.{index}"))).collect();
                if items.len() == 1 { format!("({},)", items[0]) } else { format!("({})", items.join(", ")) }
            }
            _ => expr.to_owned(),
        }
    }
}

impl Emit<'_> {
    fn line(&mut self, text: impl std::fmt::Display) {
        let _ = writeln!(self.out, "{text}");
    }

    fn blank(&mut self) {
        self.out.push('\n');
    }

    fn prelude(&mut self) {
        let krate = self.ctx.krate;
        self.line("pub trait IntoOwned {");
        self.line("    type Owned;");
        self.line("    #[must_use]");
        self.line("    fn into_owned(self) -> Self::Owned;");
        self.line("}");
        self.blank();

        for (borrowed, owned) in [
            ("::std::borrow::Cow<'a, str>", "::std::borrow::Cow<'static, str>"),
            ("::std::borrow::Cow<'a, [u8]>", "::std::borrow::Cow<'static, [u8]>"),
        ] {
            self.line(format!("impl<'a> IntoOwned for {borrowed} {{"));
            self.line(format!("    type Owned = {owned};"));
            self.line("    fn into_owned(self) -> <Self as IntoOwned>::Owned {");
            self.line("        match self {");
            self.line("            ::std::borrow::Cow::Borrowed(value) => ::std::borrow::Cow::Owned(value.to_owned()),");
            self.line("            ::std::borrow::Cow::Owned(value) => ::std::borrow::Cow::Owned(value),");
            self.line("        }");
            self.line("    }");
            self.line("}");
            self.blank();
        }

        self.line("impl<T: IntoOwned> IntoOwned for ::core::option::Option<T> {");
        self.line("    type Owned = ::core::option::Option<T::Owned>;");
        self.line("    fn into_owned(self) -> Self::Owned { self.map(IntoOwned::into_owned) }");
        self.line("}");
        self.blank();

        self.line("impl<T: IntoOwned> IntoOwned for ::std::vec::Vec<T> {");
        self.line("    type Owned = ::std::vec::Vec<T::Owned>;");
        self.line("    fn into_owned(self) -> Self::Owned { self.into_iter().map(IntoOwned::into_owned).collect() }");
        self.line("}");
        self.blank();

        self.line("impl<T: IntoOwned> IntoOwned for ::std::collections::BTreeSet<T>");
        self.line("where");
        self.line("    T::Owned: ::core::cmp::Ord,");
        self.line("{");
        self.line("    type Owned = ::std::collections::BTreeSet<T::Owned>;");
        self.line("    fn into_owned(self) -> Self::Owned { self.into_iter().map(IntoOwned::into_owned).collect() }");
        self.line("}");
        self.blank();

        self.line("impl<K: IntoOwned, V: IntoOwned> IntoOwned for ::std::collections::BTreeMap<K, V>");
        self.line("where");
        self.line("    K::Owned: ::core::cmp::Ord,");
        self.line("{");
        self.line("    type Owned = ::std::collections::BTreeMap<K::Owned, V::Owned>;");
        self.line("    fn into_owned(self) -> Self::Owned {");
        self.line("        self.into_iter().map(|(key, value)| (key.into_owned(), value.into_owned())).collect()");
        self.line("    }");
        self.line("}");
        self.blank();

        self.line("impl<T: IntoOwned, const N: usize> IntoOwned for [T; N] {");
        self.line("    type Owned = [T::Owned; N];");
        self.line("    fn into_owned(self) -> Self::Owned { self.map(IntoOwned::into_owned) }");
        self.line("}");
        self.blank();

        for arity in 1..=12 {
            let names: Vec<String> = (0..arity).map(|index| ((b'A' + index as u8) as char).to_string()).collect();
            let generics = names.iter().map(|name| format!("{name}: IntoOwned")).collect::<Vec<_>>().join(", ");
            let owned = names.iter().map(|name| format!("{name}::Owned")).collect::<Vec<_>>().join(", ");
            let values = (0..arity).map(|index| format!("self.{index}.into_owned()")).collect::<Vec<_>>().join(", ");
            let tuple = if arity == 1 { format!("({owned},)") } else { format!("({owned})") };
            let body = if arity == 1 { format!("({values},)") } else { format!("({values})") };
            let target = if arity == 1 { format!("({},)", names[0]) } else { format!("({})", names.join(", ")) };
            self.line(format!("impl<{generics}> IntoOwned for {target}"));
            self.line("{");
            self.line(format!("    type Owned = {tuple};"));
            self.line(format!("    fn into_owned(self) -> Self::Owned {{ {body} }}"));
            self.line("}");
            self.blank();
        }

        let json = if JSON { format!("{krate}::Json") } else { format!("{krate}::tyx::Json") };
        let identities = [
            "()".to_owned(),
            "bool".to_owned(),
            "u8".to_owned(),
            "u16".to_owned(),
            "u32".to_owned(),
            "u64".to_owned(),
            "i8".to_owned(),
            "i16".to_owned(),
            "i32".to_owned(),
            "i64".to_owned(),
            "f32".to_owned(),
            "f64".to_owned(),
            format!("{krate}::Uuid"),
            format!("{krate}::Timestamp"),
            json,
        ];
        for ty in identities {
            self.line(format!("impl IntoOwned for {ty} {{"));
            self.line("    type Owned = Self;");
            self.line("    fn into_owned(self) -> Self::Owned { self }");
            self.line("}");
            self.blank();
        }
    }

    fn def(&mut self, type_def: &TypeDef) -> Result<(), Error> {
        let def = &type_def.def;
        let name = ident(&def.name)?;
        let params: Vec<String> = def.params.iter().map(|p| ident(p)).collect::<Result<_, _>>()?;
        let lifetime = self.ctx.lifetime(def);
        let type_params = self.ctx.generics(lifetime, &params);
        match &def.shape {
            Shape::Newtype { ty } => {
                self.derives(false);
                let inner = self.ctx.ty(ty, &params, lifetime)?;
                self.line(format!("pub struct {name}{type_params}(pub {inner});"));
            }
            Shape::Struct { fields: Fields::Named(fields) } => {
                self.derives(false);
                self.line(format!("pub struct {name}{type_params} {{"));
                let style = FieldStyle { indent: 4, is_pub: true };
                for field in fields {
                    self.field(field, &params, lifetime, &style)?;
                }
                self.line("}");
            }
            Shape::Struct { fields: Fields::Tuple(fields) } => {
                self.derives(false);
                let items = self.tuple_items(fields, &params, lifetime, "pub ")?;
                self.line(format!("pub struct {name}{type_params}({items});"));
            }
            Shape::Enum { variants, .. } => self.enum_def(&name, variants, type_def)?,
        }
        self.blank();
        Ok(())
    }

    fn enum_def(&mut self, name: &str, variants: &[Variant], type_def: &TypeDef) -> Result<(), Error> {
        let params: Vec<String> = type_def.def.params.iter().map(|p| ident(p)).collect::<Result<_, _>>()?;
        let lifetime = self.ctx.lifetime(&type_def.def);
        let type_params = self.ctx.generics(lifetime, &params);
        let all_unit = variants.iter().all(|variant| matches!(variant.payload, Payload::Unit));
        let pinned = variants.iter().any(|variant| variant.index.is_some());
        let indexes: Vec<u32> = variant_indexes(variants.iter().map(|variant| variant.index)).collect();

        self.derives(all_unit && params.is_empty());
        if let Some(rename_all) = type_def.rename_all {
            self.line(format!("#[tyx(rename_all = \"{rename_all}\")]"));
            if JSON {
                self.line(format!("#[serde(rename_all = \"{rename_all}\")]"));
            }
        }
        if all_unit && pinned {
            self.line("#[repr(u32)]");
        }
        self.line(format!("pub enum {name}{type_params} {{"));
        for (pos, variant) in variants.iter().enumerate() {
            let disc = if all_unit && pinned { format!(" = {}", indexes[pos]) } else { String::new() };
            self.variant(variant, &params, lifetime, &disc)?;
        }
        self.line("}");
        Ok(())
    }

    fn variant(&mut self, variant: &Variant, params: &[String], lifetime: Option<&str>, disc: &str) -> Result<(), Error> {
        let name = ident(&variant.name)?;
        match &variant.payload {
            Payload::Unit => self.line(format!("    {name}{disc},")),
            Payload::Newtype { ty } => {
                let inner = self.ctx.ty(ty, params, lifetime)?;
                self.line(format!("    {name}({inner}),"));
            }
            Payload::Fields { fields: Fields::Named(fields) } => {
                self.line(format!("    {name} {{"));
                let style = FieldStyle { indent: 8, is_pub: false };
                for field in fields {
                    self.field(field, params, lifetime, &style)?;
                }
                self.line("    },");
            }
            Payload::Fields { fields: Fields::Tuple(fields) } => {
                let items = self.tuple_items(fields, params, lifetime, "")?;
                self.line(format!("    {name}({items}),"));
            }
        }
        Ok(())
    }

    fn tuple_items(&self, fields: &[Field], params: &[String], lifetime: Option<&str>, vis: &str) -> Result<String, Error> {
        let mut items = Vec::with_capacity(fields.len());
        for field in fields {
            let ty = self.ctx.field_ty(field, params, lifetime)?;
            items.push(format!("{vis}{ty}"));
        }
        Ok(items.join(", "))
    }

    fn derives(&mut self, is_copy: bool) {
        let copy = if is_copy { ", Copy, Eq" } else { "" };
        let krate = self.ctx.krate;
        let mut derive = format!("#[derive(Debug, Clone{copy}, PartialEq");
        if JSON {
            derive.push_str(&format!(", {krate}::serde::Serialize"));
            derive.push_str(&format!(", {krate}::serde::Deserialize"));
        }
        derive.push_str(&format!(", {krate}::tyx::Type)]"));
        self.line(derive);
        if JSON {
            self.line(format!("#[serde(crate = \"{krate}::serde\")]"));
        }
        self.line(format!("#[tyx(crate = {krate}::tyx)]"));
    }

    fn field(&mut self, field: &Field, params: &[String], lifetime: Option<&str>, style: &FieldStyle) -> Result<(), Error> {
        let pad = " ".repeat(style.indent);
        if field.default && !field.optional {
            self.line(format!("{pad}#[tyx(default)]"));
        }
        if JSON && (field.default || field.optional) {
            self.line(format!("{pad}#[serde(default)]"));
        }
        let name = ident(&field.name)?;
        let vis = if style.is_pub { "pub " } else { "" };
        let ty = self.ctx.field_ty(field, params, lifetime)?;
        self.line(format!("{pad}{vis}{name}: {ty},"));
        Ok(())
    }

    fn owned_impl(&mut self, def: &Def) -> Result<(), Error> {
        let name = ident(&def.name)?;
        let params: Vec<String> = def.params.iter().map(|p| ident(p)).collect::<Result<_, _>>()?;
        let lifetime = self.ctx.lifetime(def);
        if lifetime.is_none() && params.is_empty() {
            self.line(format!("impl IntoOwned for {name} {{"));
            self.line("    type Owned = Self;");
            self.line("    fn into_owned(self) -> Self::Owned { self }");
            self.line("}");
            self.blank();
            return Ok(());
        }

        let mut impl_params: Vec<String> = Vec::new();
        if lifetime.is_some() {
            impl_params.push("'a".to_owned());
        }
        impl_params.extend(params.iter().map(|param| format!("{param}: IntoOwned")));
        let mut type_params: Vec<String> = Vec::new();
        if lifetime.is_some() {
            type_params.push("'a".to_owned());
        }
        type_params.extend(params.iter().cloned());
        let mut owned_params: Vec<String> = Vec::new();
        if lifetime.is_some() {
            owned_params.push("'static".to_owned());
        }
        owned_params.extend(params.iter().map(|param| format!("<{param} as IntoOwned>::Owned")));

        let owned_ty = format!("{name}::<{}>", owned_params.join(", "));
        self.line(format!("impl<{}> IntoOwned for {name}<{}>", impl_params.join(", "), type_params.join(", ")));
        self.line("{");
        self.line(format!("    type Owned = {owned_ty};"));
        self.line("    fn into_owned(self) -> Self::Owned {");
        self.owned_body(&def.shape, &owned_ty)?;
        self.line("    }");
        self.line("}");
        self.blank();
        Ok(())
    }

    fn owned_body(&mut self, shape: &Shape, owned_ty: &str) -> Result<(), Error> {
        match shape {
            Shape::Newtype { ty } => {
                self.line(format!("        {owned_ty}({})", self.ctx.owned_expr(ty, "self.0")));
            }
            Shape::Struct { fields: Fields::Named(fields) } => {
                self.line(format!("        {owned_ty} {{"));
                for field in fields {
                    let member = ident(&field.name)?;
                    let value = self.ctx.owned_expr(&field.ty, &format!("self.{member}"));
                    self.line(format!("            {member}: {value},"));
                }
                self.line("        }");
            }
            Shape::Struct { fields: Fields::Tuple(fields) } => {
                let values: Vec<String> =
                    fields.iter().enumerate().map(|(index, field)| self.ctx.owned_expr(&field.ty, &format!("self.{index}"))).collect();
                self.line(format!("        {owned_ty}({})", values.join(", ")));
            }
            Shape::Enum { variants, .. } => {
                self.line("        match self {");
                for variant in variants {
                    let name = ident(&variant.name)?;
                    match &variant.payload {
                        Payload::Unit => self.line(format!("            Self::{name} => {owned_ty}::{name},")),
                        Payload::Newtype { ty } => {
                            let value = self.ctx.owned_expr(ty, "value");
                            self.line(format!("            Self::{name}(value) => {owned_ty}::{name}({value}),"));
                        }
                        Payload::Fields { fields: Fields::Named(fields) } => {
                            let names: Vec<String> = fields.iter().map(|field| ident(&field.name)).collect::<Result<_, _>>()?;
                            self.line(format!("            Self::{name} {{ {} }} => {owned_ty}::{name} {{", names.join(", ")));
                            for (field, member) in fields.iter().zip(&names) {
                                let value = self.ctx.owned_expr(&field.ty, member);
                                self.line(format!("                {member}: {value},"));
                            }
                            self.line("            },");
                        }
                        Payload::Fields { fields: Fields::Tuple(fields) } => {
                            let names: Vec<String> = (0..fields.len()).map(|index| format!("value{index}")).collect();
                            self.line(format!("            Self::{name}({}) => {owned_ty}::{name}(", names.join(", ")));
                            for (field, member) in fields.iter().zip(&names) {
                                let value = self.ctx.owned_expr(&field.ty, member);
                                self.line(format!("                {value},"));
                            }
                            self.line("            ),");
                        }
                    }
                }
                self.line("        }");
            }
        }
        Ok(())
    }

    fn method_types(&self, method: &MethodDef) -> Result<MethodTypes, Error> {
        let borrows_req = self.ctx.needs_owned(&method.request);
        let borrows_res = self.ctx.needs_owned(&method.response);
        let req = self.ctx.ty(&method.request, &[], borrows_req.then_some("'a"))?;
        let res_lifetime = match (borrows_res, borrows_req) {
            (false, _) => None,
            (true, true) => Some("'a"),
            (true, false) => Some("'static"),
        };
        let res = self.ctx.ty(&method.response, &[], res_lifetime)?;
        let generics = if borrows_req { "<'a>".to_owned() } else { String::new() };
        Ok(MethodTypes { req, res, generics, borrows_req, borrows_res })
    }

    fn decode_ty(&self, ty: &Ty, borrowed: bool) -> Result<String, Error> {
        self.ctx.ty(ty, &[], borrowed.then_some("'_"))
    }

    fn service(&mut self, doc: &Document, service: &ServiceDef) -> Result<(), Error> {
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

    fn service_trait(&mut self, base: &str, methods: &[MethodDef]) -> Result<(), Error> {
        let krate = self.ctx.krate;
        self.line(format!("pub trait {base}Service: Send + Sync + 'static {{"));
        for method in methods {
            let fn_name = ident(&snake(&method.name))?;
            let types = self.method_types(method)?;
            let res_ty = match method.cap_return {
                Some(_) => format!("{krate}::Capability"),
                None => types.res,
            };
            let ret = format!("::core::result::Result<{res_ty}, {krate}::RpcError>");
            self.line(format!("    fn {fn_name}{}(&self, cx: &mut {krate}::Cx, req: {})", types.generics, types.req));
            self.line(format!("        -> impl ::core::future::Future<Output = {ret}> + Send;"));
        }
        self.line("}");
        self.blank();
        Ok(())
    }

    fn server_struct(&mut self, base: &str, svc: &str) -> Result<(), Error> {
        let krate = self.ctx.krate;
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

    fn server_impl(&mut self, base: &str, svc: &str, methods: &[MethodDef]) -> Result<(), Error> {
        let krate = self.ctx.krate;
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

    fn server_arm(&mut self, svc: &str, method: &MethodDef) -> Result<(), Error> {
        let krate = self.ctx.krate;
        let fn_name = ident(&snake(&method.name))?;
        let types = self.method_types(method)?;
        let decode_ty = self.decode_ty(&method.request, types.borrows_req)?;
        let name = &method.name;
        let ord = method.ordinal;
        let idem = method.is_idempotent();

        self.line(format!("            ::core::option::Option::Some({ord}) => {{"));
        self.line(format!("                cx.set_target({svc}, {name:?}, {idem});"));
        let decode = format!("{krate}::decode::<{decode_ty}>(&req.payload)?");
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
            let resp = format!("{krate}::Response {{ payload, exported_cap: {none} }}");
            self.line(format!("                let output = self.inner.{fn_name}(cx, {arg}).await?;"));
            self.line(format!("                let payload = {krate}::encode(&output)?;"));
            self.line(format!("                ::core::result::Result::Ok({resp})"));
        }
        self.line("            }");
        Ok(())
    }

    fn client_struct(&mut self, base: &str) -> Result<(), Error> {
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

    fn client_impl(&mut self, base: &str, svc: &str, methods: &[MethodDef]) -> Result<(), Error> {
        let krate = self.ctx.krate;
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

    fn client_method(&mut self, svc: &str, method: &MethodDef) -> Result<(), Error> {
        let krate = self.ctx.krate;
        let fn_name = ident(&snake(&method.name))?;
        let types = self.method_types(method)?;
        let name = &method.name;
        let ord = method.ordinal;
        let idem = method.is_idempotent();

        if let Some(cap_svc) = &method.cap_return {
            let cap_client = format!("{}Client", ident(cap_svc)?);
            let ret = format!("{cap_client}<{krate}::CapProxy<S>>");
            self.line(format!("    pub async fn {fn_name}{}(&self, cx: &mut {krate}::Cx, req: {})", types.generics, types.req));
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

        self.line(format!("    pub async fn {fn_name}{}(&self, cx: &mut {krate}::Cx, req: {})", types.generics, types.req));
        self.line(format!("        -> ::core::result::Result<{}, {krate}::RpcError>", types.res));
        self.line("    {");
        self.emit_request_build(svc, name, ord, idem);
        self.line("        let response = self.service.call(cx, frame).await?;");
        if types.borrows_res {
            let decode_ty = self.decode_ty(&method.response, true)?;
            self.line(format!("        let output = {krate}::decode::<{decode_ty}>(&response.payload)?;"));
            self.line("        ::core::result::Result::Ok(IntoOwned::into_owned(output))");
        } else {
            self.line(format!("        {krate}::decode::<{}>(&response.payload)", types.res));
        }
        self.line("    }");
        Ok(())
    }

    fn client_pipelined_method(&mut self, svc: &str, method: &MethodDef) -> Result<(), Error> {
        let Some(cap_svc) = &method.cap_return else {
            return Ok(());
        };
        let krate = self.ctx.krate;
        let fn_name = ident(&format!("{}_pipelined", snake(&method.name)))?;
        let types = self.method_types(method)?;
        let cap_client = format!("{}Client", ident(cap_svc)?);
        let ret = format!("({krate}::PipelineWaiter, {cap_client}<{krate}::PipelineProxy<S>>)");
        let name = &method.name;
        let ord = method.ordinal;
        let idem = method.is_idempotent();

        self.line(format!("    pub fn {fn_name}{}(&self, cx: &mut {krate}::Cx, req: {})", types.generics, types.req));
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
        let krate = self.ctx.krate;
        self.line(format!("        cx.set_target({svc}, {name:?}, {idem});"));
        self.line(format!("        let payload = {krate}::encode(&req)?;"));
        self.line(format!("        let frame = {krate}::Request {{"));
        self.line(format!("            target: {krate}::Target::service({svc}),"));
        self.line(format!("            method: {name:?}.to_owned(),"));
        self.line(format!("            method_id: ::core::option::Option::Some({ord}),"));
        self.line("            payload,");
        self.line("        };");
    }
}

fn ident(name: &str) -> Result<String, Error> {
    let Some(first) = name.chars().next() else {
        return Err(Error::Codegen("empty identifier".to_owned()));
    };
    let is_valid_start = first == '_' || first.is_alphabetic();
    let is_valid_body = name.chars().all(|ch| ch == '_' || ch.is_alphanumeric());
    if !is_valid_start || !is_valid_body {
        return Err(Error::Codegen(format!("`{name}` is not a valid Rust identifier")));
    }
    if name == "_" || matches!(name, "crate" | "self" | "Self" | "super") {
        return Err(Error::Codegen(format!("`{name}` cannot be used as an identifier")));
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
