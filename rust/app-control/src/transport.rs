use super::*;
use futures_util::{SinkExt, StreamExt};

impl<S: Send + 'static> Control<S> {
    /// Starts developer control as a transport-only session; dropping it never stops
    /// application tasks or polls.
    pub fn enable(&self) -> DevSession {
        let control = self.clone();
        DevSession {
            task: tokio::spawn(async move { control.serve().await }),
        }
    }
    pub fn enable_with(&self, config: DevConfig) -> DevSession {
        let control = self.clone();
        DevSession {
            task: tokio::spawn(async move { control.serve_config(config).await }),
        }
    }
    async fn serve(&self) -> Result<()> {
        if !cfg!(debug_assertions) {
            return Err(Error::new(
                "CapabilityUnavailable",
                "application control is disabled in release builds",
            ));
        }
        let app = self.shared.lock().description["app"]
            .as_str()
            .expect("registered name")
            .to_owned();
        let instance = std::env::var("APPCTL_INSTANCE")
            .unwrap_or_else(|_| format!("{app}-{}", std::process::id()));
        let path = std::env::var("APPCTL_STATE").unwrap_or_else(|_| {
            format!(
                "{}/appctl/broker.json",
                std::env::var("XDG_RUNTIME_DIR").unwrap_or("/tmp".into())
            )
        });
        let bytes = tokio::fs::read(path).await.map_err(transport_error)?;
        let config: Value = serde_json::from_slice(&bytes).map_err(transport_error)?;
        let port = config["port"]
            .as_u64()
            .filter(|p| *p > 0 && *p <= 65535)
            .ok_or_else(|| invalid("broker port must be 1..65535"))? as u16;
        let token = required(&config, "token")?.to_owned();
        let ui_attach = std::env::var("APPCTL_UI_ATTACH")
            .ok()
            .map(|raw| {
                serde_json::from_str(&raw).map_err(|e| invalid(format!("APPCTL_UI_ATTACH: {e}")))
            })
            .transpose()?;
        self.serve_config(DevConfig {
            port,
            token,
            instance: Some(instance),
            ui_attach,
        })
        .await
    }
    async fn serve_config(&self, config: DevConfig) -> Result<()> {
        if !cfg!(debug_assertions) {
            return Err(Error::new(
                "CapabilityUnavailable",
                "application control is disabled in release builds",
            ));
        }
        let description = self.shared.lock().description.clone();
        let app = required(&description, "app")?;
        let DevConfig {
            port,
            token,
            instance,
            ui_attach,
        } = config;
        if port == 0 || token.is_empty() {
            return Err(invalid("nonzero broker port and nonempty token required"));
        }
        let instance = instance.unwrap_or_else(|| format!("{app}-{}", std::process::id()));
        if instance.is_empty() {
            return Err(invalid("instance must be nonempty"));
        }
        let mut registration = json!({"token":token,"app":app,"instanceId":instance,"build":description["build"],"platform":"rust-headless","protocolVersion":3});
        if let Some(attach) = ui_attach {
            if !attach.is_object()
                || required(&attach, "endpoint")?.is_empty()
                || required(&attach, "targetId")?.is_empty()
            {
                return Err(invalid("invalid UI attach metadata"));
            }
            registration["uiAttach"] = attach;
        }
        let (socket, _) = tokio_tungstenite::connect_async(format!("ws://127.0.0.1:{port}/apps"))
            .await
            .map_err(transport_error)?;
        let (mut sink, mut stream) = socket.split();
        sink.send(text(json!({"jsonrpc":"2.0","id":"register","method":"broker.register","params":registration}))).await.map_err(transport_error)?;
        let ack = loop {
            let message = stream
                .next()
                .await
                .ok_or_else(|| {
                    Error::new("InstanceDisconnected", "broker closed before registration")
                })?
                .map_err(transport_error)?;
            if message.is_text() {
                break message;
            }
            if message.is_close() {
                return Err(Error::new(
                    "InstanceDisconnected",
                    "broker closed before registration",
                ));
            }
        };
        let ack: Value = serde_json::from_str(ack.to_text().map_err(transport_error)?)
            .map_err(transport_error)?;
        if let Some(e) = ack.get("error") {
            return Err(Error::new(
                e["data"]["tag"].as_str().unwrap_or("Unauthorized"),
                e["message"].as_str().unwrap_or("registration rejected"),
            ));
        }
        if ack["id"] != "register" || ack["result"]["registered"] != true {
            return Err(Error::new(
                "InvalidRequest",
                "invalid broker registration acknowledgement",
            ));
        }
        let (tx, mut rx) = tokio::sync::mpsc::channel::<Value>(256);
        let mut workers = tokio::task::JoinSet::new();
        let mut subscriptions = BTreeMap::<u64, tokio::task::AbortHandle>::new();
        let mut next_subscription = 0u64;
        loop {
            tokio::select! {
                message=stream.next()=>{
                    let message=message.ok_or_else(||Error::new("InstanceDisconnected","broker disconnected"))?.map_err(transport_error)?;
                    if message.is_close(){return Err(Error::new("InstanceDisconnected","broker disconnected"));}
                    if let tokio_tungstenite::tungstenite::Message::Ping(payload)=message{sink.send(tokio_tungstenite::tungstenite::Message::Pong(payload)).await.map_err(transport_error)?;continue;}
                    if !message.is_text(){continue;}
                    let request:Value=match serde_json::from_str(message.to_text().map_err(transport_error)?){Ok(v)=>v,Err(e)=>{sink.send(text(error_response(Value::Null,Error::new("ParseError",e.to_string())))).await.map_err(transport_error)?;continue;}};
                    let id=request.get("id").cloned().unwrap_or(Value::Null);let method=request["method"].as_str().unwrap_or("");let params=request.get("params").cloned().unwrap_or(json!({}));
                    if request["jsonrpc"]!="2.0"||!(id.is_string()||id.is_number())||method.is_empty(){sink.send(text(error_response(id,Error::new("InvalidRequest","invalid RPC envelope")))).await.map_err(transport_error)?;continue;}
                    if method=="app.subscribe" {
                        let mut events=self.shared.events.subscribe();
                        let initial=if !params.is_object(){Err(invalid("params must be an object"))}else{match required(&params,"query"){Ok(name)=>self.call("app.query",json!({"name":name,"input":params.get("input").cloned().unwrap_or(json!({}))})).await,Err(e)=>Err(e)}};
                        let response=match initial {
                            Err(e)=>error_response(id,e),
                            Ok(mut initial)=>{
                                next_subscription+=1;let sid=next_subscription;initial["subscriptionId"]=json!(sid);
                                let control=self.clone();let out=tx.clone();let query=params["query"].clone();let input=params.get("input").cloned().unwrap_or(json!({}));let mut revision=initial["revision"].as_u64().unwrap_or(0);
                                subscriptions.insert(sid,workers.spawn(async move {
                                    while events.changed().await.is_ok(){
                                        match control.call("app.query",json!({"name":query,"input":input})).await{
                                            Ok(q)=>{let next=q["revision"].as_u64().unwrap_or(0);if next<revision{continue;}revision=next;if out.send(json!({"jsonrpc":"2.0","method":"app.notification","params":{"subscriptionId":sid,"query":query,"value":q["value"],"revision":next}})).await.is_err(){break;}},
                                            Err(e)=>{let _=out.send(error_response(Value::Null,e)).await;break;}
                                        }
                                    }
                                }));
                                json!({"jsonrpc":"2.0","id":id,"result":initial})
                            }
                        };
                        sink.send(text(response)).await.map_err(transport_error)?;
                    }else if method=="app.unsubscribe"{
                        let response=match params["subscriptionId"].as_u64(){Some(sid)=>{if let Some(worker)=subscriptions.remove(&sid){worker.abort();}json!({"jsonrpc":"2.0","id":id,"result":{}})},None=>error_response(id,invalid("subscriptionId must be an integer"))};
                        sink.send(text(response)).await.map_err(transport_error)?;
                    }else if method=="app.wait"||method=="app.idle"{
                        let control=self.clone();let out=tx.clone();let method=method.to_owned();workers.spawn(async move{let response=match control.call(&method,params).await{Ok(result)=>json!({"jsonrpc":"2.0","id":id,"result":result}),Err(e)=>error_response(id,e)};let _=out.send(response).await;});
                    }else{
                        let response=match self.call(method,params).await{Ok(result)=>json!({"jsonrpc":"2.0","id":id,"result":result}),Err(e)=>error_response(id,e)};
                        sink.send(text(response)).await.map_err(transport_error)?;
                    }
                },
                Some(response)=rx.recv()=>sink.send(text(response)).await.map_err(transport_error)?,
                _=workers.join_next(),if !workers.is_empty()=>{}
            }
        }
    }
}
pub(super) fn transport_error(e: impl std::fmt::Display) -> Error {
    Error::new("InstanceDisconnected", e.to_string())
}
fn text(v: Value) -> tokio_tungstenite::tungstenite::Message {
    tokio_tungstenite::tungstenite::Message::Text(v.to_string().into())
}
fn error_response(id: Value, e: Error) -> Value {
    let code = match e.tag.as_str() {
        "ParseError" => -32700,
        "InvalidRequest" => -32600,
        "MethodNotFound" | "UnknownOp" => -32601,
        "InvalidInput" => -32602,
        "InternalError" => -32603,
        _ => -32000,
    };
    let mut data = json!({"tag":e.tag,"message":e.message});
    if let Some(value) = e.data {
        data["data"] = value;
    }
    json!({"jsonrpc":"2.0","id":id,"error":{"code":code,"message":e.message,"data":data}})
}
