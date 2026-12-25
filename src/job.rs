pub use burrow_core::job::*;

#[cfg(test)]
mod tests {


    #[test]
    fn late_results_do_not_replace_newer_ones() {
        let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
        let ctx = egui::Context::default();
        let job: super::Job<u32> = Default::default();
        let (tx, rx) = tokio::sync::oneshot::channel::<()>();
        job.start(rt.handle(), &ctx, async move {
            let _ = rx.await;
            Ok(1)
        });
        job.start(rt.handle(), &ctx, async { Ok(2) });
        while job.running() {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(tx.send(()).is_err());
        assert_eq!(job.result(), Some(Ok(2)));
        job.start(rt.handle(), &ctx, std::future::pending());
        job.cancel();
        assert!(!job.running() && job.result().unwrap().is_err());
    }
}
