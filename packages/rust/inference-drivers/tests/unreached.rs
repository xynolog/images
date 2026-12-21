//! A provider that takes no connection: how long each driver waits for one,
//! at each request it sends, before it says the provider went unanswered.
//!
//! The provider is an address of this machine whose queue of connections is
//! full, so a connection asked of it is neither made nor refused. The wait
//! for one is the only thing a driver does then, and a paused clock runs
//! ahead to the end of it: each is held to a few milliseconds, however busy
//! the machine is. One refused would be no wait, and one made would be as
//! long a wait as the driver gives an answer.

#![cfg(feature = "requests")]

use std::future::Future;
use std::time::Duration;

use tokio::net::{TcpListener, TcpSocket, TcpStream};
use tokio::time::Instant;
use xynolog_inference::client::InferenceClient;
use xynolog_inference::error::InferenceError;

/// A listener on a port of its own, whose queue is as short as one is made.
fn listening() -> TcpListener {
    // What a binary that links the drivers installs as it starts.
    let _ = rustls::crypto::ring::default_provider().install_default();
    let socket = TcpSocket::new_v4().expect("a socket");
    let address = "127.0.0.1:0".parse().expect("an address");
    socket.bind(address).expect("a port");
    socket.listen(1).expect("a listener")
}

/// The address `listener` is asked at.
fn origin(listener: &TcpListener) -> String {
    format!("http://{}", listener.local_addr().expect("its address"))
}

/// The connections that fill the queue of `listener`, which accepts none of
/// them: while they stand, the machine answers no other.
async fn filling(listener: &TcpListener) -> Vec<TcpStream> {
    let address = listener.local_addr().expect("its address");
    let mut waiting = Vec::new();
    // This machine makes a connection to itself at once, where it makes one.
    let moment = Duration::from_millis(250);
    while let Ok(made) = tokio::time::timeout(moment, TcpStream::connect(address)).await {
        waiting.push(made.expect("a connection, where one is answered"));
    }
    waiting
}

/// Holds that `asked` ends for want of a connection, and answers how long it
/// waited.
async fn waited<T>(asked: impl Future<Output = Result<T, InferenceError>>) -> Duration {
    tokio::time::pause();
    let begun = Instant::now();
    let ended = tokio::time::timeout(Duration::from_secs(24 * 60 * 60), asked)
        .await
        .expect("the wait for a connection is bounded");
    let waited = begun.elapsed();
    tokio::time::resume();
    let failure = ended.err().expect("no provider was reached");
    assert!(
        matches!(failure, InferenceError::ProviderUnanswered(_)),
        "{failure:?}"
    );
    waited
}

/// Holds that `waited` is `bound`, to the few milliseconds a timer is late.
fn held_to(bound: Duration, waited: Duration) {
    let late = Duration::from_millis(20);
    assert!((bound..bound + late).contains(&waited), "{waited:?}");
}

#[cfg(feature = "ollama")]
#[tokio::test]
async fn each_request_of_an_ollama_waits_ten_seconds_for_a_connection() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use xynolog_inference_drivers::ollama::OllamaInferenceClient;

    const BOUND: Duration = Duration::from_secs(10);

    // The limits.
    let listener = listening();
    let _full = filling(&listener).await;
    let client = OllamaInferenceClient::new("llama3", &origin(&listener)).expect("a client");
    held_to(BOUND, waited(client.limits()).await);

    // A generation, of a model whose limits it learned before the provider took no more connections.
    let listener = listening();
    let client = OllamaInferenceClient::new("llama3", &origin(&listener)).expect("a client");
    let stating = async {
        let (mut asking, _) = listener.accept().await.expect("a connection");
        let body = r#"{"model_info":{"llama.context_length":8192}}"#;
        let length = body.len();
        let answer = format!(
            "HTTP/1.1 200 OK\r\ncontent-length: {length}\r\nconnection: close\r\n\r\n{body}"
        );
        asking.write_all(answer.as_bytes()).await.expect("sent");
        // Closed once the client has closed it, so that nothing of the answer is lost.
        let mut asked = Vec::new();
        asking.read_to_end(&mut asked).await.expect("read");
    };
    let (learned, ()) = tokio::join!(client.limits(), stating);
    learned.expect("its limits");
    let _full = filling(&listener).await;
    held_to(BOUND, waited(client.generate_text("p", 100, 0.0)).await);
}

#[cfg(feature = "anthropic")]
#[tokio::test]
async fn each_asking_of_an_anthropic_api_waits_five_seconds_for_a_connection() {
    use xynolog_inference_drivers::anthropic::AnthropicInferenceClient;

    // Three askings, and the least wait before the second and the third (F10).
    let bound = 3 * Duration::from_secs(5) + Duration::from_millis(375 + 750);

    let listener = listening();
    let _full = filling(&listener).await;
    let client =
        AnthropicInferenceClient::new("claude-x", &origin(&listener), "played").expect("a client");
    held_to(bound, waited(client.limits()).await);
    held_to(bound, waited(client.generate_text("p", 100, 0.0)).await);
}

#[cfg(feature = "google")]
#[tokio::test]
async fn each_asking_of_a_google_api_waits_ten_seconds_for_a_connection() {
    use xynolog_inference::catalogue::ModelFacts;
    use xynolog_inference_drivers::google::GoogleInferenceClient;

    // Three askings, and the least wait before the second and the third (F10).
    let bound = 3 * Duration::from_secs(10) + Duration::from_millis(375 + 750);

    let facts = ModelFacts {
        context_tokens: 1_048_576,
        max_input_tokens: None,
        max_output_tokens: 65_536,
        accepts_temperature: None,
        structured_output: None,
        thinking_off: false,
        efforts: Vec::new(),
        least_budget: None,
    };
    let listener = listening();
    let _full = filling(&listener).await;
    let client = GoogleInferenceClient::new("gemini-x", &origin(&listener), "played", &facts)
        .expect("a client");
    held_to(bound, waited(client.limits()).await);
    held_to(bound, waited(client.generate_text("p", 100, 0.0)).await);
}

#[cfg(feature = "openai")]
#[tokio::test]
async fn each_asking_of_an_openai_api_waits_ten_seconds_for_a_connection() {
    use xynolog_inference::catalogue::ModelFacts;
    use xynolog_inference_drivers::openai::OpenAiInferenceClient;

    // Three askings, and the least wait before the second and the third (F10).
    let bound = 3 * Duration::from_secs(10) + Duration::from_millis(375 + 750);

    let facts = ModelFacts {
        context_tokens: 400_000,
        max_input_tokens: None,
        max_output_tokens: 128_000,
        accepts_temperature: None,
        structured_output: None,
        thinking_off: false,
        efforts: Vec::new(),
        least_budget: None,
    };
    let listener = listening();
    let _full = filling(&listener).await;
    let client = OpenAiInferenceClient::new("gpt-x", &origin(&listener), "played", &facts)
        .expect("a client");
    held_to(bound, waited(client.generate_text("p", 100, 0.0)).await);
}

#[cfg(feature = "together")]
#[tokio::test]
async fn each_asking_of_a_together_api_waits_ten_seconds_for_a_connection() {
    use xynolog_inference::catalogue::ModelFacts;
    use xynolog_inference_drivers::together::TogetherInferenceClient;

    // Three askings, and the least wait before the second and the third (F10).
    let bound = 3 * Duration::from_secs(10) + Duration::from_millis(375 + 750);

    let facts = ModelFacts {
        context_tokens: 262_144,
        max_input_tokens: None,
        max_output_tokens: 16_384,
        accepts_temperature: None,
        structured_output: None,
        thinking_off: false,
        efforts: Vec::new(),
        least_budget: None,
    };
    let listener = listening();
    let _full = filling(&listener).await;
    let client = TogetherInferenceClient::new("a/model", &origin(&listener), "played", &facts)
        .expect("a client");
    held_to(bound, waited(client.limits()).await);
    held_to(bound, waited(client.generate_text("p", 100, 0.0)).await);
}
