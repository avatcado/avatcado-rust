//! Standalone installed-package consumer. The runner has no credential input or production origin.
mod common;

use avatcado::Client;
use serde_json::Value;
use std::collections::BTreeSet;
use std::time::Duration;

const KEY: &str = "avat_test_sdk_fixture";
const BUDGET: Duration = Duration::from_secs(300);

async fn check() -> Result<(), ()> {
    let url = std::env::var("AVATCADO_BASE_URL").map_err(|_| ())?;
    let port = url.strip_prefix("http://127.0.0.1:").ok_or(())?;
    if port.parse::<u16>().is_err()
        || port == "0"
        || port.starts_with('0')
        || !port.bytes().all(|b| b.is_ascii_digit())
    {
        return Err(());
    }
    let raw = std::fs::read("contract.json").map_err(|_| ())?;
    let fixture: Value = serde_json::from_slice(&raw).map_err(|_| ())?;
    let samples = fixture["cases"].as_array().ok_or(())?;
    if fixture["version"] != 1
        || samples.len() != 53
        || samples
            .iter()
            .filter_map(|s| s["id"].as_str())
            .collect::<BTreeSet<_>>()
            .len()
            != 53
    {
        return Err(());
    }
    let client = Client::builder(KEY)
        .base_url(&url)
        .timeout(BUDGET)
        .total_timeout(BUDGET)
        .build()
        .map_err(|_| ())?;
    let mut tasks = tokio::task::JoinSet::new();
    for sample in samples {
        let client = client.clone();
        let sample = sample.clone();
        tasks.spawn(async move {
            common::exercise(&client, &sample).await;
        });
    }
    while let Some(task) = tasks.join_next().await {
        task.map_err(|_| ())?;
    }
    let http = reqwest::Client::builder()
        .http1_only()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .retry(reqwest::retry::never())
        .timeout(BUDGET)
        .build()
        .map_err(|_| ())?;
    let reply = http
        .get(format!("{url}/__sdk/callbacks"))
        .bearer_auth(KEY)
        .send()
        .await
        .map_err(|_| ())?;
    if reply.status() != 200 {
        return Err(());
    }
    let actual: Vec<Value> =
        serde_json::from_slice(&reply.bytes().await.map_err(|_| ())?).map_err(|_| ())?;
    let expected: Vec<_> = samples
        .iter()
        .filter_map(|s| s["callbacks"].as_array())
        .flatten()
        .cloned()
        .collect();
    if expected.len() != 5 || expected != actual {
        return Err(());
    }
    let secret = fixture["webhook_secret"].as_str().ok_or(())?;
    for event in actual {
        common::verify_callback(&event, secret);
    }
    Ok(())
}

#[tokio::main(flavor = "current_thread")]
async fn main() {
    std::panic::set_hook(Box::new(|_| {}));
    if check().await.is_err() {
        eprintln!("Rust gateway checks failed");
        std::process::exit(1);
    }
    println!("Rust gateway checks passed");
}
