//! Proof as the cards ask for it, keeping what each settled attempt changed
//! instead of telling pages.
use std::sync::{Arc, Mutex};

use card_studio::{
    proving::CARD,
    server::{asker::CardAsker, CardRules, Changes},
};
use flow::server::{EventBus, Flow, Rules};
use proof::server::{settle, Config, Proof, Settle, Settled};
use sqlx::SqlitePool;

pub(crate) struct TestProof {
    pub proof: Proof,
    changes: Arc<Mutex<Vec<Changes>>>,
}

impl TestProof {
    pub fn new(rules: impl CardRules, pool: &SqlitePool, config: Config) -> Self {
        struct Plain;
        impl Rules for Plain {}

        let changes = Arc::<Mutex<Vec<Changes>>>::default();
        let keep = changes.clone();
        let asker = CardAsker::telling(Arc::new(rules), move |_, _, _, changed| keep.lock().unwrap().push(changed));
        let flow = Flow::new(pool.clone(), EventBus::new(), Default::default(), Plain);
        let proof = Proof::new(flow, config, Default::default())
            .asked_by(CARD, asker);
        Self { proof, changes }
    }

    /// Settle `submission` and save it: what that changed.
    pub async fn settle(
        &self,
        submission: i64,
        by: &'static str,
        settle: Settle,
        now: i64,
    ) -> Changes {
        let mut tx = self.proof.flow.pool.begin_with("BEGIN IMMEDIATE").await.unwrap();
        let settled = settle::settle_tx(&self.proof, &mut tx, submission, by, settle, now)
            .await
            .unwrap()
            .unwrap();
        tx.commit().await.unwrap();
        self.changed(settled)
    }

    /// What `settled` changed, the review queue included.
    pub fn changed(&self, settled: Settled) -> Changes {
        (settled.after)(&self.proof.flow);
        let mut changes = self.changes.lock().unwrap().pop().unwrap();
        changes.queue |= settled.queue;
        changes
    }
}
