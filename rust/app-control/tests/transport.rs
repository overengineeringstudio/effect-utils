use app_control::schemars::JsonSchema;
use app_control::{App, DevConfig};
use futures_util::{SinkExt, StreamExt};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::{
    net::TcpListener,
    time::{Duration, timeout},
};
use tokio_tungstenite::{accept_async, tungstenite::Message};

#[derive(Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Empty {}
async fn listener() -> TcpListener {
    for port in 15782..=15799 {
        if let Ok(listener) = TcpListener::bind(("127.0.0.1", port)).await {
            return listener;
        }
    }
    panic!("no permitted integration-test port available");
}
fn text(v: Value) -> Message {
    Message::Text(v.to_string().into())
}

#[tokio::test]
async fn dial_out_transport_registers_routes_streams_and_is_owned_by_session() {
    timeout(Duration::from_secs(5),async {
        let listener=listener().await;let port=listener.local_addr().unwrap().port();
        let app=App::new("transport",0u64).query::<Empty,u64>("count","Count",|s,_|*s)
            .command::<Empty,()>("increment","Increment",|s,_,_|{*s+=1;Ok(())}).build();
        let session=app.enable_with(DevConfig{port,token:"private-token".into(),instance:Some("transport-test".into()),ui_attach:Some(json!({"endpoint":"http://127.0.0.1:9222","targetId":"target"}))});
        let (tcp,_)=listener.accept().await.unwrap();let mut socket=accept_async(tcp).await.unwrap();
        let registration:Value=serde_json::from_str(socket.next().await.unwrap().unwrap().to_text().unwrap()).unwrap();
        assert_eq!(registration["method"],"broker.register");assert_eq!(registration["params"]["token"],"private-token");
        assert_eq!(registration["params"]["instanceId"],"transport-test");assert_eq!(registration["params"]["uiAttach"]["targetId"],"target");
        socket.send(text(json!({"jsonrpc":"2.0","id":"register","result":{"registered":true}}))).await.unwrap();
        socket.send(text(json!({"jsonrpc":"2.0","id":1,"method":"app.subscribe","params":{"query":"count"}}))).await.unwrap();
        let initial:Value=serde_json::from_str(socket.next().await.unwrap().unwrap().to_text().unwrap()).unwrap();
        assert_eq!(initial["result"]["value"],0);let sid=initial["result"]["subscriptionId"].clone();
        socket.send(text(json!({"jsonrpc":"2.0","id":2,"method":"app.invoke","params":{"name":"increment","returnQueries":["count"]}}))).await.unwrap();
        let mut receipt=None;let mut notification=None;
        while receipt.is_none()||notification.is_none(){let next:Value=serde_json::from_str(socket.next().await.unwrap().unwrap().to_text().unwrap()).unwrap();if next["id"]==2{receipt=Some(next);}else if next["method"]=="app.notification"{notification=Some(next);}}
        assert_eq!(receipt.unwrap()["result"]["queries"][0],json!({"name":"count","input":{},"value":1}));
        let notification=notification.unwrap();assert_eq!(notification["params"]["subscriptionId"],sid);assert_eq!(notification["params"]["value"],1);
        socket.send(text(json!({"jsonrpc":"2.0","id":3,"method":"app.unsubscribe","params":{"subscriptionId":sid}}))).await.unwrap();
        let response:Value=serde_json::from_str(socket.next().await.unwrap().unwrap().to_text().unwrap()).unwrap();assert_eq!(response["result"],json!({}));
        socket.send(text(json!({"jsonrpc":"2.0","id":4,"method":"app.describe","params":{}}))).await.unwrap();
        let response:Value=serde_json::from_str(socket.next().await.unwrap().unwrap().to_text().unwrap()).unwrap();assert!(!response.to_string().contains("private-token"));
        socket.send(Message::Text("not json".into())).await.unwrap();
        let response:Value=serde_json::from_str(socket.next().await.unwrap().unwrap().to_text().unwrap()).unwrap();assert_eq!(response["error"]["data"]["tag"],"ParseError");
        let structured: app_control::Error = serde_json::from_value(response["error"]["data"].clone()).unwrap();
        assert_eq!(structured.message, response["error"]["message"]);
        drop(session);
        match socket.next().await{None|Some(Err(_))=>{},Some(Ok(message))=>assert!(message.is_close())}
    }).await.expect("transport test deadline");
}

#[tokio::test]
async fn registration_rejection_is_reported_by_session_closed() {
    timeout(Duration::from_secs(5),async {
        let listener=listener().await;let port=listener.local_addr().unwrap().port();
        let app=App::new("rejected",()).build();let mut session=app.enable_with(DevConfig{port,token:"token".into(),instance:None,ui_attach:None});
        let (tcp,_)=listener.accept().await.unwrap();let mut socket=accept_async(tcp).await.unwrap();socket.next().await.unwrap().unwrap();
        socket.send(text(json!({"jsonrpc":"2.0","id":"register","error":{"code":-32000,"message":"duplicate","data":{"tag":"DuplicateInstance"}}}))).await.unwrap();
        let error=session.closed().await.unwrap_err();assert_eq!(error.tag,"DuplicateInstance");
    }).await.expect("transport test deadline");
}

#[tokio::test]
async fn polling_is_scope_owned_and_schedules_do_not_block_idle() {
    timeout(Duration::from_secs(5), async {
        let listener = listener().await;
        let port = listener.local_addr().unwrap().port();
        let tick = std::sync::Arc::new(tokio::sync::Notify::new());
        let notify = tick.clone();
        let app = App::new("polling", 0u64)
            .query::<Empty, u64>("count", "Count ticks", |s, _| *s)
            .command::<Empty, ()>("tick", "Poll tick", move |s, _, _| {
                *s += 1;
                notify.notify_one();
                Ok(())
            })
            .build();
        let mut session = app.enable_with(DevConfig {
            port,
            token: "token".into(),
            instance: None,
            ui_attach: None,
        });
        let (tcp, _) = listener.accept().await.unwrap();
        let mut socket = accept_async(tcp).await.unwrap();
        socket.next().await.unwrap().unwrap();
        socket
            .send(text(
                json!({"jsonrpc":"2.0","id":"register","result":{"registered":true}}),
            ))
            .await
            .unwrap();
        assert_eq!(
            session
                .poll(app.clone(), "tick", json!({}), Duration::ZERO)
                .unwrap_err()
                .tag,
            "InvalidInput"
        );
        session
            .poll(app.clone(), "tick", json!({}), Duration::from_secs(60))
            .unwrap();
        let idle = app.call("app.idle", json!({"timeoutMs":0})).await.unwrap();
        assert_eq!(idle["tasks"], json!([]));
        session
            .poll(app.clone(), "tick", json!({}), Duration::from_millis(1))
            .unwrap();
        tick.notified().await;
        assert!(
            app.call("app.query", json!({"name":"count"}))
                .await
                .unwrap()["value"]
                .as_u64()
                .unwrap()
                >= 1
        );
        assert_eq!(
            app.call("app.idle", json!({})).await.unwrap()["tasks"],
            json!([])
        );
        drop(session);
        match socket.next().await {
            None | Some(Err(_)) => {}
            Some(Ok(message)) => assert!(message.is_close()),
        }
    })
    .await
    .expect("polling test deadline");
}
