// Translation requests run on one background thread with a small async runtime,
// so the interface never waits on the network.

use crate::translation::{self, Config, TranslationResult};
use std::sync::mpsc::{channel, Receiver, Sender};

pub struct Job {
    pub id: u64,
    pub text: String,
    pub target: String,
    pub config: Config,
    pub keys: Vec<(String, Option<String>)>,
}

pub struct Done {
    pub id: u64,
    pub result: Result<TranslationResult, String>,
}

pub struct Net {
    tx: Sender<Job>,
    pub rx: Receiver<Done>,
}

impl Net {
    pub fn start(ctx: eframe::egui::Context) -> Self {
        let (tx, jobs) = channel::<Job>();
        let (done_tx, rx) = channel::<Done>();
        std::thread::Builder::new()
            .name("net".into())
            .spawn(move || {
                let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().expect("runtime");
                let http = translation::client();
                while let Ok(job) = jobs.recv() {
                    let result = rt.block_on(translate(&http, &job));
                    let _ = done_tx.send(Done { id: job.id, result });
                    ctx.request_repaint();
                }
            })
            .expect("net thread");
        Self { tx, rx }
    }

    pub fn send(&self, job: Job) {
        let _ = self.tx.send(job);
    }
}

async fn translate(http: &reqwest::Client, job: &Job) -> Result<TranslationResult, String> {
    let key = |p: &str| job.keys.iter().find(|(k, _)| k == p).and_then(|(_, v)| v.clone());
    match translation::translate_with(http, &job.config, key, &job.text, &job.target).await {
        Ok(r) => Ok(r),
        Err(e) => {
            if job.config.provider == "mymemory" {
                return Err(e);
            }
            // Fall back to the free service so reading isn't blocked, and say why on the card
            match translation::mymemory(http, &job.text, &job.target).await {
                Ok(mut r) => {
                    r.source = format!("MyMemory (Free), because {e}");
                    Ok(r)
                }
                Err(_) => Err(e),
            }
        }
    }
}
