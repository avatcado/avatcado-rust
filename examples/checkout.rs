//! Server-side checkout review. The default run is offline.
use avatcado::{Client, ErrorKind, SourceStatus, testing::MockTransport};

async fn review(client: &Client, number: &str) -> &'static str {
    match client.vat().validate(number).send().await {
        Ok(reply)
            if reply.meta.stale
                || !matches!(
                    reply.meta.source_status,
                    SourceStatus::Live | SourceStatus::Cached
                ) =>
        {
            "review source"
        }
        Ok(reply) if reply.data.valid => "verified",
        Ok(_) => "negative",
        Err(error) => match error.kind() {
            ErrorKind::InvalidInput => "edit number",
            ErrorKind::Network
            | ErrorKind::Timeout
            | ErrorKind::Unavailable
            | ErrorKind::RateLimited => "try later",
            _ => "check account",
        },
    }
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    if args.is_empty() {
        let offline = MockTransport::new([
            MockTransport::vat("DE111111111", true),
            MockTransport::vat("DE000000000", false),
            MockTransport::failure(422, "invalid_vat_format"),
            MockTransport::failure(503, "upstream_unavailable"),
        ]);
        let client = Client::builder("avat_test_sdk_fixture")
            .transport(offline.clone())
            .build()?;
        for number in ["DE111111111", "DE000000000", "DE123", "DE999999999"] {
            println!("{}", review(&client, number).await);
        }
        offline.assert_satisfied();
    } else if args == ["--test"] {
        let key = std::env::var("AVATCADO_TEST_KEY").map_err(|_| "Set AVATCADO_TEST_KEY")?;
        if !key.starts_with("avat_test_") {
            return Err("Use a test key".into());
        }
        println!("{}", review(&Client::new(key)?, "DE111111111").await);
    } else {
        return Err("Usage: checkout [--test]".into());
    }
    Ok(())
}
