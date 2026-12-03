use super::*;

/// Closed wire states; stale variants carry an earlier success, including retry errors.
#[derive(Debug, Clone, PartialEq)]
pub enum AsyncValue<T> {
    Loading,
    LoadingError(Error),
    LoadingStale(T),
    LoadingStaleError(T, Error),
    Success(T),
    Failure(Error),
    FailureStale(T, Error),
}
impl<T: Serialize> Serialize for AsyncValue<T> {
    fn serialize<S: serde::Serializer>(&self, s: S) -> std::result::Result<S::Ok, S::Error> {
        let v = match self {
            Self::Loading => json!({"_tag":"Loading","stale":false}),
            Self::LoadingError(error) => json!({"_tag":"Loading","stale":false,"error":error}),
            Self::LoadingStale(v) => json!({"_tag":"Loading","stale":true,"value":v}),
            Self::LoadingStaleError(v, e) => {
                json!({"_tag":"Loading","stale":true,"value":v,"error":e})
            }
            Self::Success(v) => json!({"_tag":"Success","stale":false,"value":v}),
            Self::Failure(e) => json!({"_tag":"Failure","stale":false,"error":e}),
            Self::FailureStale(v, e) => json!({"_tag":"Failure","stale":true,"value":v,"error":e}),
        };
        v.serialize(s)
    }
}
impl<'de, T: DeserializeOwned> Deserialize<'de> for AsyncValue<T> {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
        let mut v = Value::deserialize(d)?;
        let o = v
            .as_object_mut()
            .ok_or_else(|| serde::de::Error::custom("AsyncValue must be an object"))?;
        let tag = o.remove("_tag");
        let stale = o.remove("stale");
        let value = o.remove("value");
        let error = o.remove("error");
        let parse = |v| serde_json::from_value(v).map_err(serde::de::Error::custom);
        if !o.is_empty() {
            return Err(serde::de::Error::custom("unknown AsyncValue field"));
        }
        match (
            tag.as_ref().and_then(Value::as_str),
            stale.and_then(|s| s.as_bool()),
            value,
            error,
        ) {
            (Some("Loading"), Some(false), None, None) => Ok(Self::Loading),
            (Some("Loading"), Some(false), None, Some(error)) => Ok(Self::LoadingError(
                serde_json::from_value(error).map_err(serde::de::Error::custom)?,
            )),
            (Some("Loading"), Some(true), Some(v), None) => Ok(Self::LoadingStale(parse(v)?)),
            (Some("Loading"), Some(true), Some(v), Some(e)) => Ok(Self::LoadingStaleError(
                parse(v)?,
                serde_json::from_value(e).map_err(serde::de::Error::custom)?,
            )),
            (Some("Success"), Some(false), Some(v), None) => Ok(Self::Success(parse(v)?)),
            (Some("Failure"), Some(false), None, Some(e)) => Ok(Self::Failure(
                serde_json::from_value(e).map_err(serde::de::Error::custom)?,
            )),
            (Some("Failure"), Some(true), Some(v), Some(e)) => Ok(Self::FailureStale(
                parse(v)?,
                serde_json::from_value(e).map_err(serde::de::Error::custom)?,
            )),
            _ => Err(serde::de::Error::custom("invalid AsyncValue state")),
        }
    }
}
impl<T: JsonSchema> JsonSchema for AsyncValue<T> {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        format!("AsyncValue_{}", T::schema_name()).into()
    }
    fn json_schema(g: &mut schemars::SchemaGenerator) -> schemars::Schema {
        let value = g.subschema_for::<T>();
        let error = g.subschema_for::<Error>();
        let states = [("Loading",false,false,false),("Loading",false,false,true),("Loading",true,true,false),("Loading",true,true,true),("Success",false,true,false),("Failure",false,false,true),("Failure",true,true,true)].into_iter().map(|(tag,stale,has_value,has_error)| {
            let mut props = json!({"_tag":{"const":tag},"stale":{"const":stale}}); let mut required = vec!["_tag","stale"];
            if has_value { props["value"]=encode(&value); required.push("value"); } if has_error { props["error"]=encode(&error); required.push("error"); }
            json!({"type":"object","additionalProperties":false,"properties":props,"required":required})
        }).collect::<Vec<_>>();
        serde_json::from_value(json!({"oneOf":states})).expect("valid schema")
    }
}
