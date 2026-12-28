//! Posting error reports, against a notifier that reaches nothing.

use std::collections::VecDeque;

use super::*;
use crate::Delivery;

/// Answers in turn, then with `Retry`.
#[derive(Default)]
struct Server {
    answers: Mutex<VecDeque<Delivery>>,
    /// Address, token and body of every post.
    posts: Mutex<Vec<(String, Option<String>, String)>>,
}

#[async_trait]
impl Notifier for Server {
    fn toast(&self, _: &str, _: &str) {}
    async fn webhook(&self, _: &SecretString, _: &str) -> bool {
        false
    }
    async fn report(
        &self,
        url: &SecretString,
        token: Option<&SecretString>,
        body: &str,
    ) -> Delivery {
        self.posts.lock().unwrap().push((
            url.expose().clone(),
            token.map(|t| t.expose().clone()),
            body.to_owned(),
        ));
        let next = self.answers.lock().unwrap().pop_front();
        next.unwrap_or(Delivery::Retry)
    }
}

async fn reporting(on: bool) -> (Rig, Arc<Server>) {
    let rig = Rig::new(false).await;
    let server = Arc::new(Server::default());
    rig.engine.notify_with(server.clone());
    let mut settings = rig.engine.settings().unwrap();
    settings.reports.enabled = on;
    settings.reports.notice_accepted = on;
    rig.engine.set_settings(settings).await.unwrap();
    (rig, server)
}

async fn save(rig: &Rig) {
    let url = Some("https://reports.example/FAKE".into());
    rig.engine.set_report_address(url).await.unwrap();
    let token = Some("FAKE-SERVICE-TOKEN".into());
    rig.engine.set_report_token(token).await.unwrap();
}

#[tokio::test]
async fn nothing_is_posted_while_off_or_without_an_address() {
    let (rig, server) = reporting(false).await;
    save(&rig).await;
    assert!(!rig.engine.send_report("{}").await);
    let (rig, without) = reporting(true).await;
    assert!(!rig.engine.send_report("{}").await);
    assert!(server.posts.lock().unwrap().is_empty());
    assert!(without.posts.lock().unwrap().is_empty());
}

#[tokio::test]
async fn an_address_must_be_https() {
    let (rig, _) = reporting(true).await;
    let plain = Some("http://reports.example/FAKE".into());
    assert!(rig.engine.set_report_address(plain).await.is_err());
    assert_eq!(rig.engine.has_report_secrets().unwrap(), (false, false));
}

#[tokio::test(start_paused = true)]
async fn a_failing_post_is_tried_four_times_with_growing_waits() {
    let (rig, server) = reporting(true).await;
    save(&rig).await;
    let from = tokio::time::Instant::now();
    assert!(!rig.engine.send_report("{}").await);
    assert_eq!(server.posts.lock().unwrap().len(), 4);
    assert_eq!(from.elapsed().as_secs(), 2 + 4 + 8);
}

#[tokio::test(start_paused = true)]
async fn it_stops_once_sent_or_refused() {
    for (answers, sent, posts) in [
        (vec![Delivery::Retry, Delivery::Sent], true, 2),
        (vec![Delivery::Refused], false, 1),
    ] {
        let (rig, server) = reporting(true).await;
        save(&rig).await;
        server.answers.lock().unwrap().extend(answers);
        assert_eq!(rig.engine.send_report("{}").await, sent);
        let got = server.posts.lock().unwrap().clone();
        assert_eq!(got.len(), posts);
        let expected = (
            "https://reports.example/FAKE".to_owned(),
            Some("FAKE-SERVICE-TOKEN".to_owned()),
            "{}".to_owned(),
        );
        assert_eq!(got[0], expected);
    }
}
