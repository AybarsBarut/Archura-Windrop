// SPDX-License-Identifier: GPL-2.0-only
//! Run with no args to request a connection. Supplying a file still requires a choice.
use windrop_sdk::{Client, Target};
use std::io::{self, Write};

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), String> {
    let client = Client::discover()?;
    let Some(file) = std::env::args().nth(1) else {
        println!("{}", client.status().await?);
        return Ok(());
    };
    if client.status().await?["linked"] != true {
        return Err(
            "Enable this app in Settings > General > Connect other apps, then retry.".into(),
        );
    }
    let mut choices: Vec<Target> = vec![];
    for _ in 0..5 {
        let list = client.devices().await?;
        for row in list["devices"].as_array().ok_or("invalid_response")? {
            if row["available"] != true || row["target"].is_null() {
                continue;
            }
            let target: Target =
                serde_json::from_value(row["target"].clone()).map_err(|_| "invalid_response")?;
            choices.push(target);
            println!("{}: {} ({})", choices.len(), row["name"], row["kind"]);
        }
        if !choices.is_empty() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_secs(2)).await;
    }
    if choices.is_empty() {
        return Err("No available devices".into());
    }
    print!("Send {file:?} to device number (Enter to stop): ");
    io::stdout().flush().map_err(|_| "stdout")?;
    let mut line = String::new();
    io::stdin().read_line(&mut line).map_err(|_| "stdin")?;
    let Some(i) = line
        .trim()
        .parse::<usize>()
        .ok()
        .and_then(|n| n.checked_sub(1))
    else {
        return Ok(());
    };
    let target = choices.get(i).ok_or("invalid_selection")?.clone();
    let mut job = client.send_files(target, vec![file]).await?;
    let id = job["id"].as_str().ok_or("invalid_response")?.to_owned();
    loop {
        println!("{job}");
        if job["terminal"] == true {
            return if job["state"] == "sent" {
                Ok(())
            } else {
                Err("not_sent".into())
            };
        }
        job = client
            .watch(&id, job["seq"].as_u64().ok_or("invalid_response")?)
            .await?;
    }
}
