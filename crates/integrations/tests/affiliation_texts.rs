//! What a producer asks, read, and the texts of an Affiliation Request,
//! written, by the Claude API's adapter against the fake server, with
//! answers written from Anthropic's documentation (see the fixtures'
//! README), and marketing's `RequestWriting` end to end on a real temporary
//! database.

use std::sync::Arc;
use std::time::Duration;

use chrono::{NaiveDate, TimeZone, Utc};
use futures::executor::block_on;
use mascate_integrations::{Anthropic, Pause};
use mascate_kernel::testing::ManualClock;
use mascate_kernel::{PlatformError, RecordId};
use mascate_marketing::{
    Audience, BriefAsk, ChannelFacts, ChannelKind, CopyRequest, CopyShape, CopyWriter, MIGRATIONS,
    ProfileAbout, ProfileAsk, ProfileChannel, PromoterProfile, RequestBrief, RequestWriting,
    Written,
};
use mascate_platform::testing::{FakeHttpServer, MemorySecretStore};
use mascate_platform::{Database, Secret, SecretStore, migrate};
use serde_json::{Value, json};

const MESSAGES: &str = "/v1/messages";
const SHAPES: [(CopyShape, &str, &str); 2] = [
    (
        CopyShape::ProducerAsks,
        "message-producer-asks.json",
        "o modelo se recusou a ler este texto",
    ),
    (
        CopyShape::AffiliationRequest,
        "message-affiliation-request.json",
        "o modelo se recusou a escrever estes textos",
    ),
];

fn fixture(name: &str) -> String {
    let path = format!(
        "{}/tests/fixtures/anthropic/{name}",
        env!("CARGO_MANIFEST_DIR")
    );
    std::fs::read_to_string(&path).unwrap_or_else(|error| panic!("{path}: {error}"))
}

struct NoPause;

impl Pause for NoPause {
    fn pause(&self, _: Duration) {}
}

/// The Claude API at a fake server, with the key `sk-ant-test`.
fn setup() -> (FakeHttpServer, Anthropic) {
    let server = FakeHttpServer::start();
    let store = Arc::new(MemorySecretStore::default());
    store
        .write("ANTHROPIC_API_KEY", &Secret::new("sk-ant-test"))
        .unwrap();
    let anthropic =
        Anthropic::new(server.url(), "Mascate/test", store).with_pause(Arc::new(NoPause));
    (server, anthropic)
}

fn request(shape: CopyShape) -> CopyRequest {
    CopyRequest {
        model: "claude-sonnet-5-6".into(),
        instructions: "As regras".into(),
        prompt: "<dados>\nOi\n</dados>".into(),
        shape,
    }
}

fn sent_schema(server: &FakeHttpServer) -> Value {
    let body: Value = serde_json::from_str(&server.received()[0].body).unwrap();
    body["output_config"]["format"]["schema"].clone()
}

#[test]
fn the_asks_are_read_with_their_kind_and_excerpt() {
    let (server, anthropic) = setup();
    server.serve(MESSAGES, 200, fixture("message-producer-asks.json"));

    let Ok(Written::ProducerAsks(asks)) = anthropic.write(&request(CopyShape::ProducerAsks)) else {
        panic!("no asks");
    };
    let kinds: Vec<_> = asks.iter().map(|ask| ask.kind).collect();
    assert_eq!(
        kinds,
        [
            ProfileAsk::Channel,
            ProfileAsk::PromotionPlan,
            ProfileAsk::Other
        ]
    );
    assert_eq!(asks[1].excerpt, "me conte como pretende divulgar");

    let item = &sent_schema(&server)["properties"]["asks"]["items"];
    assert_eq!(
        item["properties"]["kind"]["enum"],
        json!([
            "channel",
            "experience",
            "results",
            "promotion_plan",
            "content_sample",
            "contact",
            "other"
        ])
    );
    assert_eq!(item["required"], json!(["kind", "text", "excerpt"]));
    assert_eq!(item["additionalProperties"], json!(false));
}

#[test]
fn the_texts_are_asked_with_their_own_json_schema() {
    let (server, anthropic) = setup();
    server.serve(MESSAGES, 200, fixture("message-affiliation-request.json"));

    let Ok(Written::AffiliationRequest(texts)) =
        anthropic.write(&request(CopyShape::AffiliationRequest))
    else {
        panic!("no texts");
    };
    assert!(texts.message.starts_with("Olá! Sou fotógrafo"));
    assert_eq!(texts.plan.lines().count(), 3);
    assert_eq!(texts.posts.len(), 2);

    let schema = sent_schema(&server);
    assert_eq!(schema["required"], json!(["message", "plan", "posts"]));
    assert_eq!(schema["additionalProperties"], json!(false));
}

#[test]
fn each_shape_fails_as_the_others_do() {
    for (shape, answer, refusal) in SHAPES {
        let (server, anthropic) = setup();
        let write = || anthropic.write(&request(shape));

        server.serve(MESSAGES, 401, fixture("error-401.json"));
        assert_eq!(write(), Err(PlatformError::Expired));

        server.serve(MESSAGES, 200, fixture("message-refusal.json"));
        assert_eq!(write(), Err(PlatformError::Refused(refusal.into())));

        for cut in [
            "message-max-tokens.json",
            "message-schema-enforcement-failed.json",
            "message-pitch.json",
        ] {
            server.serve(MESSAGES, 200, fixture(cut));
            assert!(
                matches!(
                    write(),
                    Err(PlatformError::Refused(_) | PlatformError::Failed(_))
                ),
                "{shape:?} {cut}"
            );
        }

        let before = server.received().len();
        server.serve(MESSAGES, 429, fixture("error-429.json"));
        assert_eq!(write(), Err(PlatformError::RateLimited));
        assert_eq!(server.received().len() - before, 4, "{shape:?}");

        server.serve(MESSAGES, 429, fixture("error-429.json"));
        server.then_serve(MESSAGES, 200, fixture(answer));
        assert!(write().is_ok(), "{shape:?}");
    }
}

#[test]
fn a_request_is_read_and_written_by_the_claude_api() {
    let (server, anthropic) = setup();
    block_on(async {
        let dir = tempfile::tempdir().unwrap();
        let clock = Arc::new(ManualClock::at(
            Utc.with_ymd_and_hms(2026, 12, 27, 15, 0, 0).unwrap(),
        ));
        let database = Arc::new(
            Database::open(&dir.path().join("mascate.db"))
                .await
                .unwrap(),
        );
        migrate(&database, clock.as_ref(), &[MIGRATIONS])
            .await
            .unwrap();
        let writing = RequestWriting::new(database, clock);

        server.serve(MESSAGES, 200, fixture("message-producer-asks.json"));
        let read = writing
            .read_asks(
                &anthropic,
                "Só aprovo quem tem pelo menos 5 mil seguidores no Instagram.\nE me conte como \
                 pretende divulgar!",
            )
            .await
            .unwrap();
        // The text never asks for a CNPJ.
        assert_eq!((read.asks.len(), read.dropped), (2, 1));

        server.serve(MESSAGES, 200, fixture("message-affiliation-request.json"));
        let written = writing
            .write_texts(
                &anthropic,
                &RequestBrief {
                    product: "Curso de Fotografia".into(),
                    platform: "Hotmart".into(),
                    asks: read
                        .asks
                        .into_iter()
                        .map(|ask| BriefAsk {
                            kind: ask.kind,
                            text: ask.text,
                        })
                        .collect(),
                    profile: PromoterProfile {
                        about: ProfileAbout {
                            introduction: "Sou fotógrafo.".into(),
                            ..ProfileAbout::default()
                        },
                        channels: vec![ProfileChannel {
                            channel: RecordId::from_u128(1),
                            name: "Lente Simples".into(),
                            kind: ChannelKind::Instagram,
                            facts: ChannelFacts {
                                address: "https://instagram.com/lentesimples".into(),
                                audience: Some(Audience {
                                    size: 5_200,
                                    checked_on: NaiveDate::from_ymd_opt(2026, 12, 20).unwrap(),
                                }),
                                posts: "dicas de luz com o celular".into(),
                            },
                        }],
                    },
                    practices: Vec::new(),
                },
            )
            .await
            .unwrap();
        assert!(
            written
                .message
                .ends_with("https://instagram.com/lentesimples")
        );
        assert!(written.missing.is_empty());
    });
    for sent in server.received() {
        assert!(!sent.body.contains("instagram.com"), "{}", sent.body);
    }
}
