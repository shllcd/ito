use tyx::ir::{Def, Field, Fields, Payload, Shape, Ty, Variant};

use crate::error::IdlError;
use crate::lexer::{Token, TokenKind, tokenize};
use crate::schema::{Annotation, AnnotationArg, Document, MethodDef, RenameAll, ServiceDef, TypeDef};

pub fn parse(source: &str) -> Result<Document, IdlError> {
    let tokens = tokenize(source)?;
    let mut parser = Parser { tokens, pos: 0 };
    let mut doc = parser.document()?;
    doc.resolve_and_validate()?;
    Ok(doc)
}

struct Parser {
    tokens: Vec<Token>,
    pos: usize,
}

impl Parser {
    fn peek(&self) -> &Token {
        &self.tokens[self.pos.min(self.tokens.len() - 1)]
    }

    fn advance(&mut self) -> Token {
        let token = self.peek().clone();
        if self.pos + 1 < self.tokens.len() {
            self.pos += 1;
        }
        token
    }

    fn expect(&mut self, expected: &TokenKind) -> Result<Token, IdlError> {
        let token = self.advance();
        if &token.kind == expected {
            return Ok(token);
        }
        let message = format!("expected `{expected:?}`, found `{:?}`", token.kind);
        Err(IdlError::syntax(token.line, token.column, message))
    }

    fn expect_ident(&mut self) -> Result<(String, usize, usize), IdlError> {
        let token = self.advance();
        let TokenKind::Ident(name) = token.kind else {
            let message = format!("expected identifier, found `{:?}`", token.kind);
            return Err(IdlError::syntax(token.line, token.column, message));
        };
        Ok((name, token.line, token.column))
    }

    fn expect_number(&mut self) -> Result<(u32, usize, usize), IdlError> {
        let token = self.advance();
        let TokenKind::Number(value) = token.kind else {
            let message = format!("expected integer, found `{:?}`", token.kind);
            return Err(IdlError::syntax(token.line, token.column, message));
        };
        Ok((value, token.line, token.column))
    }

    fn eat(&mut self, kind: &TokenKind) -> bool {
        if &self.peek().kind == kind {
            self.advance();
            true
        } else {
            false
        }
    }

    fn document(&mut self) -> Result<Document, IdlError> {
        let mut namespace = String::new();
        let mut types = Vec::new();
        let mut services = Vec::new();

        while self.peek().kind != TokenKind::Eof {
            let annotations = self.parse_annotations()?;
            let (keyword, line, column) = self.expect_ident()?;
            match keyword.as_str() {
                "namespace" => namespace = self.parse_namespace(&namespace, line, column)?,
                "table" => types.push(self.table_def(&namespace, annotations)?),
                "enum" => types.push(self.enum_def(&namespace, annotations)?),
                "union" => types.push(self.union_def(&namespace, annotations)?),
                "service" => services.push(self.service_def(annotations)?),
                other => {
                    let message = format!("unexpected top-level keyword `{other}`");
                    return Err(IdlError::syntax(line, column, message));
                }
            }
        }

        Ok(Document { namespace, types, services })
    }

    fn parse_annotations(&mut self) -> Result<Vec<Annotation>, IdlError> {
        let mut annotations = Vec::new();
        while self.eat(&TokenKind::At) {
            let (name, _, _) = self.expect_ident()?;
            let args = self.parse_annotation_args()?;
            annotations.push(Annotation { name, args });
        }
        Ok(annotations)
    }

    fn parse_annotation_args(&mut self) -> Result<Vec<AnnotationArg>, IdlError> {
        if !self.eat(&TokenKind::LParen) {
            return Ok(Vec::new());
        }
        let mut args = Vec::new();
        while self.peek().kind != TokenKind::RParen {
            let token = self.advance();
            let arg = match token.kind {
                TokenKind::Ident(val) => AnnotationArg::Ident(val),
                TokenKind::Number(val) => AnnotationArg::Number(val),
                TokenKind::StringLit(val) => AnnotationArg::String(val),
                other => {
                    let msg = format!("unexpected annotation argument `{other:?}`");
                    return Err(IdlError::syntax(token.line, token.column, msg));
                }
            };
            args.push(arg);
            if !self.eat(&TokenKind::Comma) {
                break;
            }
        }
        self.expect(&TokenKind::RParen)?;
        Ok(args)
    }

    fn parse_type_params(&mut self) -> Result<Vec<String>, IdlError> {
        if !self.eat(&TokenKind::Lt) {
            return Ok(Vec::new());
        }
        let mut params = Vec::new();
        while self.peek().kind != TokenKind::Gt {
            let (param, _, _) = self.expect_ident()?;
            params.push(param);
            if !self.eat(&TokenKind::Comma) {
                break;
            }
        }
        self.expect(&TokenKind::Gt)?;
        Ok(params)
    }

    fn parse_namespace(&mut self, existing: &str, line: usize, column: usize) -> Result<String, IdlError> {
        if !existing.is_empty() {
            return Err(IdlError::syntax(line, column, "namespace is already declared"));
        }
        let (first, _, _) = self.expect_ident()?;
        let mut parts = vec![first];
        while self.eat(&TokenKind::Dot) {
            let (part, _, _) = self.expect_ident()?;
            parts.push(part);
        }
        self.expect(&TokenKind::Semicolon)?;
        Ok(parts.join("."))
    }

    fn table_def(&mut self, namespace: &str, annotations: Vec<Annotation>) -> Result<TypeDef, IdlError> {
        let (name, _, _) = self.expect_ident()?;
        let params = self.parse_type_params()?;
        self.expect(&TokenKind::LBrace)?;
        let fields = self.named_fields(TokenKind::Semicolon, &params)?;
        self.expect(&TokenKind::RBrace)?;
        let shape = Shape::Struct { fields: Fields::Named(fields) };
        type_def(Def { name, module: namespace.to_owned(), params, shape }, annotations)
    }

    fn named_fields(&mut self, separator: TokenKind, params: &[String]) -> Result<Vec<Field>, IdlError> {
        let mut fields = Vec::new();
        while self.peek().kind != TokenKind::RBrace {
            fields.push(self.parse_field(params)?);
            if !self.eat(&separator) {
                break;
            }
        }
        Ok(fields)
    }

    fn parse_field(&mut self, params: &[String]) -> Result<Field, IdlError> {
        let (name, _, _) = self.expect_ident()?;
        self.expect(&TokenKind::Colon)?;
        let ty = self.ty(params)?;
        let optional = self.eat(&TokenKind::Question);
        let default = self.parse_default_modifier()?;
        if optional && default {
            let token = self.peek();
            let message = format!("field `{name}` cannot be both optional and default");
            return Err(IdlError::syntax(token.line, token.column, message));
        }
        Ok(Field { name, ty, optional, default })
    }

    fn parse_default_modifier(&mut self) -> Result<bool, IdlError> {
        if !self.eat(&TokenKind::Equals) {
            return Ok(false);
        }
        let (word, line, column) = self.expect_ident()?;
        if word != "default" {
            let message = format!("expected `default`, found `{word}`");
            return Err(IdlError::syntax(line, column, message));
        }
        Ok(true)
    }

    fn enum_def(&mut self, namespace: &str, annotations: Vec<Annotation>) -> Result<TypeDef, IdlError> {
        let (name, _, _) = self.expect_ident()?;
        self.parse_enum_backing()?;
        self.expect(&TokenKind::LBrace)?;
        let mut variants = Vec::new();
        while self.peek().kind != TokenKind::RBrace {
            variants.push(self.parse_enum_variant()?);
            if !self.eat(&TokenKind::Comma) {
                break;
            }
        }
        self.expect(&TokenKind::RBrace)?;
        let shape = Shape::Enum { variants, tag: None, other: None };
        type_def(Def { name, module: namespace.to_owned(), params: Vec::new(), shape }, annotations)
    }

    fn parse_enum_backing(&mut self) -> Result<(), IdlError> {
        if !self.eat(&TokenKind::Colon) {
            return Ok(());
        }
        let (repr, line, column) = self.expect_ident()?;
        if !matches!(repr.as_str(), "u8" | "u16" | "u32") {
            let message = format!("enum backing type must be u8, u16, or u32, found `{repr}`");
            return Err(IdlError::syntax(line, column, message));
        }
        Ok(())
    }

    fn parse_enum_variant(&mut self) -> Result<Variant, IdlError> {
        let (name, _, _) = self.expect_ident()?;
        let index = if self.eat(&TokenKind::Equals) { Some(self.expect_number()?.0) } else { None };
        Ok(Variant { name, index, payload: Payload::Unit })
    }

    fn union_def(&mut self, namespace: &str, annotations: Vec<Annotation>) -> Result<TypeDef, IdlError> {
        let (name, _, _) = self.expect_ident()?;
        let params = self.parse_type_params()?;
        self.expect(&TokenKind::LBrace)?;
        let mut variants = Vec::new();
        while self.peek().kind != TokenKind::RBrace {
            variants.push(self.parse_union_variant(&params)?);
            if !self.eat(&TokenKind::Comma) {
                break;
            }
        }
        self.expect(&TokenKind::RBrace)?;
        let shape = Shape::Enum { variants, tag: None, other: None };
        type_def(Def { name, module: namespace.to_owned(), params, shape }, annotations)
    }

    fn parse_union_variant(&mut self, params: &[String]) -> Result<Variant, IdlError> {
        let (name, _, _) = self.expect_ident()?;
        let payload = if self.eat(&TokenKind::LParen) {
            let ty = self.ty(params)?;
            self.expect(&TokenKind::RParen)?;
            Payload::Newtype { ty }
        } else if self.eat(&TokenKind::LBrace) {
            let fields = self.named_fields(TokenKind::Comma, params)?;
            self.expect(&TokenKind::RBrace)?;
            Payload::Fields { fields: Fields::Named(fields) }
        } else {
            Payload::Unit
        };
        Ok(Variant { name, index: None, payload })
    }

    fn service_def(&mut self, annotations: Vec<Annotation>) -> Result<ServiceDef, IdlError> {
        let (name, _, _) = self.expect_ident()?;
        self.expect(&TokenKind::LBrace)?;
        let mut methods = Vec::new();
        let mut next_ordinal: u16 = 0;
        while self.peek().kind != TokenKind::RBrace {
            let method = self.parse_method(next_ordinal)?;
            next_ordinal = method.ordinal.saturating_add(1);
            methods.push(method);
        }
        self.expect(&TokenKind::RBrace)?;
        Ok(ServiceDef { name, annotations, methods })
    }

    fn parse_method(&mut self, default_ordinal: u16) -> Result<MethodDef, IdlError> {
        let mut annotations = self.parse_annotations()?;
        let (keyword, line, column) = self.expect_ident()?;
        if keyword != "rpc" {
            return Err(IdlError::syntax(line, column, format!("expected `rpc`, found `{keyword}`")));
        }

        let (name, _, _) = self.expect_ident()?;
        let ordinal = self.parse_method_ordinal(default_ordinal)?;
        self.expect(&TokenKind::LParen)?;
        let request = if self.peek().kind == TokenKind::RParen { Ty::Unit } else { self.ty(&[])? };
        self.expect(&TokenKind::RParen)?;

        self.expect(&TokenKind::Arrow)?;
        let response = self.ty(&[])?;
        self.parse_trailing_method_attr(&mut annotations)?;
        self.expect(&TokenKind::Semicolon)?;

        Ok(MethodDef { name, ordinal, request, response, cap_return: None, annotations })
    }

    fn parse_method_ordinal(&mut self, default_ordinal: u16) -> Result<u16, IdlError> {
        if !self.eat(&TokenKind::At) {
            return Ok(default_ordinal);
        }
        let (value, line, column) = self.expect_number()?;
        let msg = format!("ordinal @{value} exceeds u16::MAX");
        u16::try_from(value).map_err(|_| IdlError::syntax(line, column, msg))
    }

    fn parse_trailing_method_attr(&mut self, annotations: &mut Vec<Annotation>) -> Result<(), IdlError> {
        if !self.eat(&TokenKind::LParen) {
            return Ok(());
        }
        let (attr, _, _) = self.expect_ident()?;
        self.expect(&TokenKind::RParen)?;
        annotations.push(Annotation { name: attr, args: Vec::new() });
        Ok(())
    }

    fn ty(&mut self, params: &[String]) -> Result<Ty, IdlError> {
        if self.eat(&TokenKind::LParen) {
            self.expect(&TokenKind::RParen)?;
            return Ok(Ty::Unit);
        }
        if self.eat(&TokenKind::LBracket) {
            let inner = self.ty(params)?;
            self.expect(&TokenKind::RBracket)?;
            return Ok(Ty::Seq { of: Box::new(inner) });
        }
        if self.eat(&TokenKind::LBrace) {
            let key = self.ty(params)?;
            self.expect(&TokenKind::Colon)?;
            let value = self.ty(params)?;
            self.expect(&TokenKind::RBrace)?;
            return Ok(Ty::Map { key: Box::new(key), value: Box::new(value) });
        }

        let (name, _, _) = self.expect_ident()?;
        if let Some(index) = params.iter().position(|param| param == &name) {
            return Ok(Ty::Param { index });
        }
        if let Some(prim) = primitive_ty(&name) {
            return Ok(prim);
        }
        let args = self.parse_type_args(params)?;
        Ok(Ty::Named { name, args })
    }

    fn parse_type_args(&mut self, params: &[String]) -> Result<Vec<Ty>, IdlError> {
        if !self.eat(&TokenKind::Lt) {
            return Ok(Vec::new());
        }
        let mut args = Vec::new();
        while self.peek().kind != TokenKind::Gt {
            args.push(self.ty(params)?);
            if !self.eat(&TokenKind::Comma) {
                break;
            }
        }
        self.expect(&TokenKind::Gt)?;
        Ok(args)
    }
}

fn type_def(def: Def, annotations: Vec<Annotation>) -> Result<TypeDef, IdlError> {
    let rename_all = rename_all(&def, &annotations)?;
    Ok(TypeDef { def, rename_all })
}

fn rename_all(def: &Def, annotations: &[Annotation]) -> Result<Option<RenameAll>, IdlError> {
    let Some(annotation) = annotations.iter().find(|annotation| annotation.name == "rename_all") else {
        return Ok(None);
    };
    if !matches!(def.shape, Shape::Enum { .. }) {
        let message = format!("type `{}`: @rename_all renames enum variants", def.name);
        return Err(IdlError::Validation(message));
    }
    let [AnnotationArg::Ident(case)] = annotation.args.as_slice() else {
        let message = format!("type `{}`: @rename_all takes one case name", def.name);
        return Err(IdlError::Validation(message));
    };
    let Some(rename_all) = RenameAll::from_name(case) else {
        let message = format!("type `{}`: unsupported @rename_all case `{case}`", def.name);
        return Err(IdlError::Validation(message));
    };
    Ok(Some(rename_all))
}

fn primitive_ty(name: &str) -> Option<Ty> {
    let table: &[(&str, Ty)] = &[
        ("unit", Ty::Unit),
        ("bool", Ty::Bool),
        ("u8", Ty::U8),
        ("u16", Ty::U16),
        ("u32", Ty::U32),
        ("u64", Ty::U64),
        ("i8", Ty::I8),
        ("i16", Ty::I16),
        ("i32", Ty::I32),
        ("i64", Ty::I64),
        ("f32", Ty::F32),
        ("f64", Ty::F64),
        ("string", Ty::Str),
        ("bytes", Ty::Bytes),
        ("json", Ty::Json),
        ("uuid", Ty::Uuid),
        ("timestamp", Ty::Timestamp),
    ];
    table.iter().find(|(keyword, _)| *keyword == name).map(|(_, ty)| ty.clone())
}
