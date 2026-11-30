use std::collections::BTreeMap;
use std::collections::btree_map::Entry;
use std::fmt::Write as _;

use ito_idl::ir::{Def, Field, Fields, Payload, Schema, Shape, Ty, Variant};
use ito_idl::{Document, ServiceDef};

use crate::error::BuildError;

const PRELUDE: &str = r#"import { Codec, type Schema, type Ty } from "tyxrs";

export class RpcError extends Error {
  constructor(
    readonly code: string,
    readonly status: number,
    message: string,
  ) {
    super(`${code}: ${message}`);
  }
}

export interface CallOptions {
  headers?: Record<string, string>;
  signal?: AbortSignal;
}

export interface TransportRequest {
  service: string;
  method: string;
  requestTy: Ty;
  responseTy: Ty;
  body: unknown;
  options?: CallOptions;
}

export type Interceptor = (
  req: TransportRequest,
  next: (req: TransportRequest) => Promise<unknown>,
) => Promise<unknown>;

export interface ClientConfig {
  baseUrl: string;
  fetch?: typeof fetch;
  headers?: Record<string, string>;
  interceptors?: Interceptor[];
}

const TYX = "application/tyx";

export class Transport {
  private readonly baseUrl: string;
  private readonly fetcher: typeof fetch;
  private readonly headers: Record<string, string>;
  private readonly interceptors: Interceptor[];
  private readonly codec: Codec<TyxTypes>;

  constructor(config: ClientConfig, activeSchema: Schema = schema) {
    this.baseUrl = config.baseUrl.replace(/\/+$/, "");
    this.fetcher = config.fetch ?? globalThis.fetch.bind(globalThis);
    this.headers = config.headers ?? {};
    this.interceptors = config.interceptors ?? [];
    this.codec = new Codec<TyxTypes>(activeSchema);
  }

  async invoke<Req, Res>(
    service: string,
    method: string,
    requestTy: Ty,
    responseTy: Ty,
    body: Req,
    options?: CallOptions,
  ): Promise<Res> {
    const dispatch = (index: number, req: TransportRequest): Promise<unknown> => {
      const interceptor = this.interceptors[index];
      if (interceptor) {
        return interceptor(req, (nextReq) => dispatch(index + 1, nextReq));
      }
      return this.send(req);
    };
    return (await dispatch(0, { service, method, requestTy, responseTy, body, options })) as Res;
  }

  private async send(req: TransportRequest): Promise<unknown> {
    const url = `${this.baseUrl}/${req.service}/${req.method}`;
    const headers: Record<string, string> = {
      accept: TYX,
      "content-type": TYX,
      ...this.headers,
      ...req.options?.headers,
    };
    const encodedBody = this.codec.encode(req.requestTy, req.body) as Uint8Array<ArrayBuffer>;
    const response = await this.fetcher(url, {
      method: "POST",
      headers,
      body: encodedBody,
      signal: req.options?.signal,
    });
    return this.readTyx(response, req.responseTy);
  }

  private async readTyx(response: Response, responseTy: Ty): Promise<unknown> {
    const bytes = new Uint8Array(await response.arrayBuffer());
    if (!response.ok) {
      try {
        const err = this.codec.decode("RpcError", bytes) as { code: string; message: string };
        throw new RpcError(err.code, response.status, err.message);
      } catch (caught) {
        if (caught instanceof RpcError) throw caught;
        throw new RpcError("protocol", response.status, `HTTP ${response.status}`);
      }
    }
    if (responseTy.kind === "unit") {
      return null;
    }
    return this.codec.decode(responseTy, bytes);
  }
}
"#;

pub fn render(doc: &Document) -> Result<String, BuildError> {
    render_many(std::slice::from_ref(doc))
}

pub fn render_many(docs: &[Document]) -> Result<String, BuildError> {
    let mut out = String::from(PRELUDE);
    out.push('\n');

    let merged = merge_schemas(docs)?;
    let full_schema = with_rpc_error_defs(&merged);
    let schema_json = to_json(&full_schema)?;
    let _ = writeln!(out, "export const schema: Schema = {schema_json};\n");

    for def in &merged.types {
        render_def(&mut out, def);
    }
    render_type_map(&mut out, &merged);
    for doc in docs {
        for service in &doc.services {
            render_service(&mut out, doc, service)?;
        }
    }
    Ok(out)
}

fn merge_schemas(docs: &[Document]) -> Result<Schema, BuildError> {
    let mut merged: BTreeMap<String, Def> = BTreeMap::new();
    for def in docs.iter().flat_map(|doc| doc.schema().types) {
        match merged.entry(def.name.clone()) {
            Entry::Vacant(slot) => {
                slot.insert(def);
            }
            Entry::Occupied(slot) if slot.get() != &def => {
                return Err(BuildError::Codegen(format!("conflicting definition for `{}`", slot.key())));
            }
            Entry::Occupied(_) => {}
        }
    }
    Ok(Schema { types: merged.into_values().collect() })
}

fn with_rpc_error_defs(schema: &Schema) -> Schema {
    let mut types = schema.types.clone();
    if !types.iter().any(|def| def.name == "Code") {
        types.push(code_def());
    }
    if !types.iter().any(|def| def.name == "RpcError") {
        types.push(rpc_error_def());
    }
    Schema { types }
}

fn code_def() -> Def {
    let variants = [
        ("InvalidArgument", 1),
        ("Unauthenticated", 2),
        ("PermissionDenied", 3),
        ("NotFound", 4),
        ("AlreadyExists", 5),
        ("Unavailable", 6),
        ("DeadlineExceeded", 7),
        ("UnsupportedFormat", 8),
        ("Protocol", 9),
        ("Internal", 10),
    ]
    .into_iter()
    .map(|(name, index)| Variant { name: name.to_owned(), index: Some(index), payload: Payload::Unit })
    .collect();
    Def {
        name: "Code".to_owned(),
        module: "ito_core".to_owned(),
        params: Vec::new(),
        shape: Shape::Enum { variants, tag: None, other: None },
    }
}

fn rpc_error_def() -> Def {
    let code_ty = Ty::Named { name: "Code".to_owned(), args: Vec::new() };
    let fields = vec![
        Field { name: "code".to_owned(), ty: code_ty, optional: false, default: false },
        Field { name: "message".to_owned(), ty: Ty::Str, optional: false, default: false },
    ];
    Def {
        name: "RpcError".to_owned(),
        module: "ito_core".to_owned(),
        params: Vec::new(),
        shape: Shape::Struct { fields: Fields::Named(fields) },
    }
}

fn render_type_map(out: &mut String, schema: &Schema) {
    let _ = writeln!(out, "export interface TyxTypes {{");
    for def in &schema.types {
        if def.params.is_empty() {
            let _ = writeln!(out, "  {}: {};", def.name, def.name);
        }
    }
    let _ = writeln!(out, "  RpcError: {{ code: string; message: string }};");
    let _ = writeln!(out, "}}\n");
}

fn render_def(out: &mut String, def: &Def) {
    let type_params = ts_generics(&def.params);
    match &def.shape {
        Shape::Newtype { ty } => {
            let _ = writeln!(out, "export type {}{type_params} = {};\n", def.name, ts_ty(ty, &def.params));
        }
        Shape::Struct { fields: Fields::Named(fields) } => {
            let _ = writeln!(out, "export interface {}{type_params} {{", def.name);
            for field in fields {
                emit_field(out, field, &def.params, 2);
            }
            let _ = writeln!(out, "}}\n");
        }
        Shape::Struct { fields: Fields::Tuple(fields) } => {
            let items: Vec<String> = fields.iter().map(|field| ts_ty(&field.ty, &def.params)).collect();
            let _ = writeln!(out, "export type {}{type_params} = [{}];\n", def.name, items.join(", "));
        }
        Shape::Enum { variants, .. } => {
            let rendered: Vec<String> = variants.iter().map(|v| render_variant(v, &def.params)).collect();
            let joined = rendered.join("\n  | ");
            let _ = writeln!(out, "export type {}{type_params} =\n  | {joined};\n", def.name);
        }
    }
}

fn ts_generics(params: &[String]) -> String {
    if params.is_empty() { String::new() } else { format!("<{}>", params.join(", ")) }
}

fn emit_field(out: &mut String, field: &Field, params: &[String], indent: usize) {
    let pad = " ".repeat(indent);
    let opt = if field.optional { "?" } else { "" };
    let _ = writeln!(out, "{pad}{}{opt}: {};", field.name, ts_ty(&field.ty, params));
}

fn render_variant(variant: &Variant, params: &[String]) -> String {
    match &variant.payload {
        Payload::Unit => format!("{:?}", variant.name),
        Payload::Newtype { ty } => format!("{{ {}: {} }}", variant.name, ts_ty(ty, params)),
        Payload::Fields { fields: Fields::Named(fields) } => {
            let body: Vec<String> = fields
                .iter()
                .map(|field| {
                    let opt = if field.optional { "?" } else { "" };
                    format!("{}{opt}: {}", field.name, ts_ty(&field.ty, params))
                })
                .collect();
            format!("{{ {}: {{ {} }} }}", variant.name, body.join("; "))
        }
        Payload::Fields { fields: Fields::Tuple(fields) } => {
            let items: Vec<String> = fields.iter().map(|field| ts_ty(&field.ty, params)).collect();
            format!("{{ {}: [{}] }}", variant.name, items.join(", "))
        }
    }
}

fn render_service(out: &mut String, doc: &Document, service: &ServiceDef) -> Result<(), BuildError> {
    let qualified = doc.qualified_service_name(service);
    let _ = writeln!(out, "export class {}Client {{", service.name);
    let _ = writeln!(out, "  private readonly transport: Transport;");
    let _ = writeln!(out, "  constructor(config: ClientConfig | Transport) {{");
    let ctor = "config instanceof Transport ? config : new Transport(config)";
    let _ = writeln!(out, "    this.transport = {ctor};");
    let _ = writeln!(out, "  }}");

    for method in &service.methods {
        if method.cap_return.is_some() {
            continue;
        }
        let name = camel(&method.name);
        let req_ty = ts_ty(&method.request, &[]);
        let res_ty = ts_ty(&method.response, &[]);
        let req_ir = to_json(&method.request)?;
        let res_ir = to_json(&method.response)?;
        let method_name = &method.name;

        if method.request == Ty::Unit {
            let _ = writeln!(out, "  {name}(options?: CallOptions): Promise<{res_ty}> {{");
            let args = format!("{qualified:?}, {method_name:?}, {req_ir}, {res_ir}, null, options");
            let _ = writeln!(out, "    return this.transport.invoke({args});");
            let _ = writeln!(out, "  }}");
        } else {
            let _ = writeln!(out, "  {name}(req: {req_ty}, options?: CallOptions): Promise<{res_ty}> {{");
            let args = format!("{qualified:?}, {method_name:?}, {req_ir}, {res_ir}, req, options");
            let _ = writeln!(out, "    return this.transport.invoke({args});");
            let _ = writeln!(out, "  }}");
        }
    }
    let _ = writeln!(out, "}}\n");
    Ok(())
}

fn is_number(ty: &Ty) -> bool {
    let is_unsigned = matches!(ty, Ty::U8 | Ty::U16 | Ty::U32 | Ty::U64);
    let is_signed = matches!(ty, Ty::I8 | Ty::I16 | Ty::I32 | Ty::I64);
    is_unsigned || is_signed || matches!(ty, Ty::F32 | Ty::F64)
}

fn ts_ty(ty: &Ty, params: &[String]) -> String {
    if is_number(ty) {
        return "number".to_owned();
    }
    match ty {
        Ty::Unit => "null".to_owned(),
        Ty::Bool => "boolean".to_owned(),
        Ty::Str | Ty::Uuid | Ty::Timestamp => "string".to_owned(),
        Ty::Bytes => "Uint8Array".to_owned(),
        Ty::Json => "unknown".to_owned(),
        Ty::Option { of } => format!("{} | null", ts_ty(of, params)),
        Ty::Seq { of } | Ty::Set { of } | Ty::Array { of, .. } => format!("{}[]", ts_ty(of, params)),
        Ty::Map { key, value } => format!("Record<{}, {}>", ts_ty(key, params), ts_ty(value, params)),
        Ty::Tuple { of } => {
            let items: Vec<String> = of.iter().map(|item| ts_ty(item, params)).collect();
            format!("[{}]", items.join(", "))
        }
        Ty::Named { name, args } if args.is_empty() => name.clone(),
        Ty::Named { name, args } => {
            let items: Vec<String> = args.iter().map(|a| ts_ty(a, params)).collect();
            format!("{name}<{}>", items.join(", "))
        }
        Ty::Param { index } => params.get(*index).cloned().unwrap_or_else(|| "unknown".to_owned()),
        _ => "unknown".to_owned(),
    }
}

fn to_json(value: &impl serde::Serialize) -> Result<String, BuildError> {
    serde_json::to_string(value).map_err(|err| BuildError::Codegen(err.to_string()))
}

fn camel(name: &str) -> String {
    let mut chars = name.chars();
    let Some(first) = chars.next() else {
        return String::new();
    };
    let mut out: String = first.to_lowercase().collect();
    out.push_str(chars.as_str());
    out
}
