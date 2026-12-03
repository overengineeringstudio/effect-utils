use super::*;

impl<S: Send + 'static> Control<S> {
    /// Schema-derived types and the native Tauri adapter's typed invoking surface.
    pub async fn typescript(&self) -> Result<String> {
        let g = self.shared.lock();
        let mut out = format!(
            "// GENERATED — DO NOT EDIT. Source: app-control runtime operation schemas.\n// machineVersion: {}\nexport type Invoke = <T>(command: string, args?: Record<string, unknown>) => Promise<T>;\n",
            g.description["build"]["machineVersion"]
                .as_str()
                .expect("build identity")
        );
        for (name, op) in &g.ops {
            for (suffix, field) in [("Input", "input"), ("Receipt", "output")] {
                let schema = &op.description[field];
                out.push_str(&format!(
                    "export type {}{} = {};\n",
                    pascal(name),
                    suffix,
                    ts_schema(schema, schema, 0)?
                ));
            }
        }
        let tasks = g.description["ops"]
            .as_array()
            .expect("operation list")
            .iter()
            .find(|op| op["name"] == "tasks")
            .expect("built-in tasks query");
        for (suffix, field) in [("Input", "input"), ("Receipt", "output")] {
            let schema = &tasks[field];
            out.push_str(&format!(
                "export type Tasks{suffix} = {};\n",
                ts_schema(schema, schema, 0)?
            ));
        }
        out.push_str("export type SnapshotEntry =\n");
        for (name, op) in &g.ops {
            if !matches!(op.handler, Handler::Command(_)) {
                let ty = pascal(name);
                out.push_str(&format!(
                    "  | {{ name: {}; input: {ty}Input; value: {ty}Receipt['value'] }}\n",
                    encode(name)
                ));
            }
        }
        out.push_str("  | { name: 'tasks'; input: TasksInput; value: TasksReceipt['value'] };\nexport type AppFrame = { revision: number; queries: SnapshotEntry[] };\nexport function makeCommands(invoke: Invoke) { return {\n");
        for (name, op) in &g.ops {
            let ty = pascal(name);
            let native = snake(name);
            if op.no_input {
                out.push_str(&format!(
                    "  {}: (): Promise<{ty}Receipt> => invoke<{ty}Receipt>({}),\n",
                    encode(name),
                    encode(native)
                ));
            } else {
                out.push_str(&format!("  {}: (input: {ty}Input): Promise<{ty}Receipt> => invoke<{ty}Receipt>({}, input),\n",encode(name),encode(native)));
            }
        }
        out.push_str(
            "  appSnapshot: (): Promise<AppFrame> => invoke<AppFrame>('app_snapshot'),\n}; }\n",
        );
        Ok(out)
    }
}
fn pascal(name: &str) -> String {
    let mut chars = name.chars();
    chars
        .next()
        .map(|c| c.to_uppercase().collect::<String>() + chars.as_str())
        .unwrap_or_default()
}
fn snake(name: &str) -> String {
    let mut out = String::new();
    for c in name.chars() {
        if c.is_uppercase() {
            if !out.is_empty() {
                out.push('_');
            }
            out.extend(c.to_lowercase());
        } else {
            out.push(c);
        }
    }
    out
}
fn ts_schema(s: &Value, root: &Value, depth: usize) -> Result<String> {
    if depth > 64 {
        return Err(Error::new(
            "InvalidInput",
            "recursive schema cannot be emitted as an inline TypeScript type",
        ));
    }
    if s == &json!(true) {
        return Ok("unknown".into());
    }
    if s == &json!(false) {
        return Ok("never".into());
    }
    if let Some(r) = s["$ref"].as_str() {
        let target = root
            .pointer(
                r.strip_prefix('#')
                    .ok_or_else(|| invalid("external schema references are not supported"))?,
            )
            .ok_or_else(|| invalid("unresolved schema reference"))?;
        return ts_schema(target, root, depth + 1);
    }
    if let Some(v) = s.get("const") {
        return Ok(v.to_string());
    }
    if let Some(a) = s["enum"].as_array() {
        return Ok(a
            .iter()
            .map(Value::to_string)
            .collect::<Vec<_>>()
            .join(" | "));
    }
    for (field, join) in [("oneOf", " | "), ("anyOf", " | "), ("allOf", " & ")] {
        if let Some(a) = s[field].as_array() {
            return Ok(format!(
                "({})",
                a.iter()
                    .map(|v| ts_schema(v, root, depth + 1))
                    .collect::<Result<Vec<_>>>()?
                    .join(join)
            ));
        }
    }
    if let Some(types) = s["type"].as_array() {
        return Ok(types
            .iter()
            .map(|t| {
                let mut branch = s.clone();
                branch["type"] = t.clone();
                ts_schema(&branch, root, depth + 1)
            })
            .collect::<Result<Vec<_>>>()?
            .join(" | "));
    }
    Ok(match s["type"].as_str() {
        Some("null") => "null".into(),
        Some("boolean") => "boolean".into(),
        Some("integer" | "number") => "number".into(),
        Some("string") => "string".into(),
        Some("array") => {
            if let Some(items) = s["prefixItems"].as_array() {
                format!(
                    "[{}]",
                    items
                        .iter()
                        .map(|v| ts_schema(v, root, depth + 1))
                        .collect::<Result<Vec<_>>>()?
                        .join(", ")
                )
            } else {
                format!("Array<{}>", ts_schema(&s["items"], root, depth + 1)?)
            }
        }
        Some("object") => {
            let mut fields = Vec::new();
            if let Some(props) = s["properties"].as_object() {
                for (name, value) in props {
                    let required = s["required"]
                        .as_array()
                        .is_some_and(|a| a.contains(&json!(name)));
                    fields.push(format!(
                        "{}{}: {}",
                        encode(name),
                        if required { "" } else { "?" },
                        ts_schema(value, root, depth + 1)?
                    ));
                }
            }
            let object = format!("{{ {} }}", fields.join("; "));
            if s["additionalProperties"].is_object() {
                format!(
                    "{object} & Record<string, {}>",
                    ts_schema(&s["additionalProperties"], root, depth + 1)?
                )
            } else {
                object
            }
        }
        _ => "unknown".into(),
    })
}
