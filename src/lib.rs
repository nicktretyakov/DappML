use alloy::primitives::{Address, Bytes, U256};
use alloy::providers::{Provider, RootProvider};
use alloy::rpc::types::eth::{Filter, TransactionRequest, TransactionInput};
use alloy::transports::{BoxTransport, Transport, TransportError};
use alloy::network::Ethereum;
use alloy::rpc::client::RpcClient;
use alloy_json_rpc::{RequestPacket, ResponsePacket, RpcError};
use futures::future::LocalBoxFuture;
use gloo_timers::future::TimeoutFuture;
use hex::decode;
use js_sys::{Function, Promise, Reflect};
use serde_json;
use std::sync::Arc;
use tower::Service;
use wasm_bindgen::prelude::*;
use wasm_bindgen_futures::{JsFuture, spawn_local};
use yew::prelude::*;

#[wasm_bindgen]
extern "C" {
    #[wasm_bindgen(thread_local_v2)]
    static ETHEREUM: js_sys::Object;
}

// Custom Eip1193Transport
#[derive(Clone, Debug)]
struct Eip1193Transport;

unsafe impl Send for Eip1193Transport {}
unsafe impl Sync for Eip1193Transport {}

impl Service<RequestPacket> for Eip1193Transport {
    type Response = ResponsePacket;
    type Error = TransportError;
    type Future = LocalBoxFuture<'static, Result<Self::Response, Self::Error>>;

    fn poll_ready(
        &mut self,
        _cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Result<(), Self::Error>> {
        std::task::Poll::Ready(Ok(()))
    }

    fn call(&mut self, req: RequestPacket) -> Self::Future {
        let req_str = serde_json::to_string(&req).unwrap();
        Box::pin(async move {
            let req_json: serde_json::Value =
                serde_json::from_str(&req_str).map_err(|e| RpcError::ser_err(e))?;
            let req_js = serde_wasm_bindgen::to_value(&req_json)
                .map_err(|e| RpcError::local_usage_str(&e.to_string()))?;
            let eth_obj = ETHEREUM.with(|eth| JsValue::from(eth.clone()));
            let request_fn: Function = Reflect::get(&eth_obj, &"request".into())
                .map_err(|_| RpcError::local_usage_str("No ethereum.request"))?
                .dyn_into()
                .map_err(|_| RpcError::local_usage_str("Not function"))?;
            let promise: Promise = request_fn
                .call1(&JsValue::NULL, &req_js)
                .map_err(|_| RpcError::local_usage_str("Call failed"))?
                .dyn_into()
                .map_err(|_| RpcError::local_usage_str("Not promise"))?;
            let js_result = JsFuture::from(promise)
                .await
                .map_err(|e| RpcError::local_usage_str(&format!("RPC error: {:?}", e)))?;
            let resp: ResponsePacket = serde_wasm_bindgen::from_value(js_result).map_err(|e| {
                RpcError::local_usage_str(&format!("Deserialization error: {}", e))
            })?;
            Ok(resp)
        })
    }
}


#[function_component(App)]
fn app() -> Html {
    let provider = use_state(|| None::<Arc<RootProvider<Eip1193Transport, Ethereum>>>);
    let accounts = use_state(|| vec![] as Vec<String>);
    let result = use_state(|| String::new());
    let connected = use_state(|| false);

    // Connect Wallet
    let connect = {
        let accounts = accounts.clone();
        let provider = provider.clone();
        let connected = connected.clone();
        Callback::from(move |_| {
            let provider_for_spawn = provider.clone();
            let accounts_for_spawn = accounts.clone();
            let connected_for_spawn = connected.clone();
            spawn_local(async move {
                let transport = Eip1193Transport;
                let client = RpcClient::new(transport, true);
                provider_for_spawn.set(Some(Arc::new(RootProvider::new(client))));
                let eth_obj = ETHEREUM.with(|eth| JsValue::from(eth.clone()));
                if let Ok(request_fn) = Reflect::get(&eth_obj, &"request".into())
                    .and_then(|r| r.dyn_into::<Function>())
                {
                    if let Ok(promise) = request_fn.call1(
                        &JsValue::NULL,
                        &serde_wasm_bindgen::to_value(
                            &serde_json::json!({"method": "eth_requestAccounts"}),
                        )
                        .unwrap(),
                    )
                    .and_then(|p| p.dyn_into::<Promise>())
                    {
                        if let Ok(js_accs) = JsFuture::from(promise)
                            .await
                            .and_then(|v| v.dyn_into::<js_sys::Array>())
                        {
                            let accs: Vec<String> = (0..js_accs.length())
                                .map(|i| js_accs.get(i).as_string().unwrap_or_default())
                                .collect();
                            accounts_for_spawn.set(accs);
                            connected_for_spawn.set(true);
                        }
                    }
                }
            });
        })
    };

    // Get Balance
    let get_balance = {
        let provider = provider.clone();
        let result = result.clone();
        Callback::from(move |_| {
            if let Some(p) = (*provider).clone() {
                let res = result.clone();
                spawn_local(async move {
                    let addr = "0xYourAddress".parse::<Address>().unwrap();
                    match p.get_balance(addr).await {
                        Ok(bal) => res.set(format!("Balance: {}", bal)),
                        Err(e) => res.set(format!("Error: {:?}", e)),
                    }
                });
            }
        })
    };

    // Send TX
    let send_tx = {
        let provider = provider.clone();
        let result = result.clone();
        Callback::from(move |_| {
            if let Some(p) = (*provider).clone() {
                let res = result.clone();
                spawn_local(async move {
                    let tx = TransactionRequest::default()
                        .to("0xRecipient".parse::<Address>().unwrap())
                        .value(U256::from(1000000000000u64));
                    match p.send_transaction(tx).await {
                        Ok(pending) => {
                            let receipt = pending.get_receipt().await.unwrap();
                            res.set(format!("TX Receipt: {:?}", receipt.transaction_hash));
                        }
                        Err(e) => res.set(format!("Error: {:?}", e)),
                    }
                });
            }
        })
    };

    // Contract Query (balanceOf)
    let query_contract = {
        let provider = provider.clone();
        let result = result.clone();
        Callback::from(move |_| {
            if let Some(p) = (*provider).clone() {
                let res = result.clone();
                spawn_local(async move {
                    let contract_addr = "0xYourERC20Address".parse::<Address>().unwrap();
                    let addr = "0xYourAddress".parse::<Address>().unwrap();
                    let mut data = vec![0x70, 0xa0, 0x82, 0x31]; // balanceOf selector
                    let addr_bytes = addr.to_vec();
                    let mut padded = vec![0u8; 32 - addr_bytes.len()];
                    padded.extend_from_slice(&addr_bytes);
                    data.extend_from_slice(&padded);
                    let call = TransactionRequest::default()
                        .to(contract_addr)
                        .input(TransactionInput::from(Bytes::from(data)));
                    match p.call(&call).await {
                        Ok(output) => {
                            let balance = U256::from_be_slice(&*output);
                            res.set(format!("Balance: {}", balance));
                        }
                        Err(e) => res.set(format!("Error: {:?}", e)),
                    }
                });
            }
        })
    };

    // DeFi Reserves
    let defi_reserves = {
        let provider = provider.clone();
        let result = result.clone();
        Callback::from(move |_| {
            if let Some(p) = (*provider).clone() {
                let res = result.clone();
                spawn_local(async move {
                    let pair_addr = "0xYourUniswapPair".parse::<Address>().unwrap();
                    let data = vec![0x09, 0x0c, 0x7b, 0x7a]; // getReserves selector
                    let call = TransactionRequest::default().to(pair_addr).input(TransactionInput::from(Bytes::from(data)));
                    match p.call(&call).await {
                        Ok(output) => res.set(format!("Reserves: {:?}", output)),
                        Err(e) => res.set(format!("Error: {:?}", e)),
                    }
                });
            }
        })
    };

    // Monitoring (Poll logs)
    let monitor = {
        let provider = provider.clone();
        let result = result.clone();
        Callback::from(move |_| {
            if let Some(p) = (*provider).clone() {
                let res = result.clone();
                spawn_local(async move {
                    loop {
                        let filter =
                            Filter::default().address(vec!["0xYourContract".parse().unwrap()]);
                        match p.get_logs(&filter).await {
                            Ok(logs) => {
                                res.set(format!("Logs found: {}", logs.len()));
                                TimeoutFuture::new(5000).await;
                            }
                            Err(e) => {
                                res.set(format!("Error: {:?}", e));
                                break;
                            }
                        }
                    }
                });
            }
        })
    };

    // Deploy Test Contract & Query
    let test_deploy = {
        let provider = provider.clone();
        let result = result.clone();
        Callback::from(move |_| {
            if let Some(p) = (*provider).clone() {
                let res = result.clone();
                spawn_local(async move {
                    let bytecode_hex = "608060405234801561001057600080fd5b5060f78061001f6000396000f3006080604052348015600f57600080fd5b506004361060325760003560e01c80632e64cec11460375780636057361d146051575b600080fd5b603f60005481565b60405190815260200160405180910390f35b606f6000546000548082030190555b005b";
                    let bytecode = Bytes::from(decode(bytecode_hex).unwrap());
                    let tx = TransactionRequest::default().input(TransactionInput::from(bytecode));
                    match p.send_transaction(tx).await {
                        Ok(pending) => {
                            let receipt = pending.get_receipt().await.unwrap();
                            if let Some(addr) = receipt.contract_address {
                                res.set(format!("Deployed at: {:?}", addr));
                                let data = vec![0x2e, 0x64, 0xce, 0xc1]; // retrieve selector
                                let call = TransactionRequest::default().to(addr).input(TransactionInput::from(Bytes::from(data)));
                                match p.call(&call).await {
                                    Ok(output) => {
                                        let value = U256::from_be_slice(&*output);
                                        res.set(format!("Test Value: {}", value));
                                    }
                                    Err(e) => res.set(format!("Error: {:?}", e)),
                                }
                            }
                        }
                        Err(e) => res.set(format!("Error: {:?}", e)),
                    }
                });
            }
        })
    };

    // Oracle Update
    let oracle_update = {
        let provider = provider.clone();
        let result = result.clone();
        Callback::from(move |_| {
            if let Some(p) = (*provider).clone() {
                let res = result.clone();
                spawn_local(async move {
                    let oracle_addr = "0xYourOracleAddress".parse::<Address>().unwrap();
                    let mut data = vec![0x42, 0x96, 0x6c, 0x68]; // updateData selector
                    let oracle_data = b"oracle data";
                    let len = oracle_data.len() as u64;
                    let len_bytes: [u8; 32] = U256::from(len).to_be_bytes();
                    data.extend_from_slice(&len_bytes);
                    let mut padded_data = oracle_data.to_vec();
                    padded_data.resize(((padded_data.len() + 31) / 32) * 32, 0);
                    data.extend_from_slice(&padded_data);
                    let tx = TransactionRequest::default()
                        .to(oracle_addr)
                        .input(TransactionInput::from(Bytes::from(data)));
                    match p.send_transaction(tx).await {
                        Ok(pending) => res.set(format!("Oracle TX: {:?}", pending.tx_hash())),
                        Err(e) => res.set(format!("Error: {:?}", e)),
                    }
                });
            }
        })
    };

    // ERC20 Deploy & Transfer (Placeholder)
    let erc20_action = {
        let provider = provider.clone();
        let result = result.clone();
        Callback::from(move |_| {
            if let Some(p) = (*provider).clone() {
                let res = result.clone();
                spawn_local(async move {
                    let bytecode_hex = "YourERC20BytecodeWithout0x";
                    let bytecode = Bytes::from(decode(bytecode_hex).unwrap());
                    let tx = TransactionRequest::default().input(TransactionInput::from(bytecode));
                    match p.send_transaction(tx).await {
                        Ok(pending) => res.set(format!("ERC20 Deploy TX: {:?}", pending.tx_hash())),
                        Err(e) => res.set(format!("Error: {:?}", e)),
                    }
                    // Transfer would be a separate call
                });
            }
        })
    };

    // ML Placeholder
    let ml_predict = {
        let result = result.clone();
        Callback::from(move |_| {
            let pred = 10.0 * 2.0 + 5.0;
            result.set(format!("ML Prediction: {}", pred));
        })
    };

    html! {
        <div>
            <h1>{"Unified Blockchain DApp"}</h1>
            <p>{"Status: "} { if *connected { "Connected" } else { "Disconnected" } }</p>
            <p>{"Accounts: "} { accounts.join(", ") }</p>
            <button onclick={connect}>{"Connect MetaMask"}</button>
            <button onclick={get_balance}>{"Get Balance"}</button>
            <button onclick={send_tx}>{"Send TX"}</button>
            <button onclick={query_contract}>{"Query Contract"}</button>
            <button onclick={defi_reserves}>{"DeFi Reserves"}</button>
            <button onclick={monitor}>{"Start Monitoring"}</button>
            <button onclick={test_deploy}>{"Test Deploy"}</button>
            <button onclick={oracle_update}>{"Update Oracle"}</button>
            <button onclick={erc20_action}>{"ERC20 Action"}</button>
            <button onclick={ml_predict}>{"ML Predict"}</button>
            <p>{"Result: "} { &*result }</p>
        </div>
    }
}

#[wasm_bindgen(start)]
pub fn run_app() {
    yew::Renderer::<App>::new().render();
}
