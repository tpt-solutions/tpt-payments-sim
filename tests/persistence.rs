//! The audit log is written to a file store as the run goes, and reads back unchanged.

use std::path::PathBuf;

use tpt_mnemosyne_core::{AgentId, MemoryEntry, SessionId, KIND_NOTE};
use tpt_mnemosyne_store::FileStore;
use tpt_payments_sim::money::nzd;
use tpt_payments_sim::network::Faults;
use tpt_payments_sim::{default_policy, SimError, Simulation};

const PAN: &str = "4000000000000002";

fn temp_path(name: &str) -> PathBuf {
    std::env::temp_dir().join(format!("tpt-payments-sim-test-{}-{name}.mnemo", std::process::id()))
}

#[test]
fn audit_log_is_persisted_as_it_is_written() {
    let path = temp_path("persist");
    let _ = std::fs::remove_file(&path);
    let (store, _) = FileStore::open(&path).unwrap();

    let faults = Faults {
        drop_request_permille: 50,
        drop_response_permille: 50,
    };
    let mut s = Simulation::new(4, faults, default_policy());
    s.issuer_mut().add_account(PAN, nzd("5000"));
    s.attach_store(store).unwrap();
    for i in 0..20u64 {
        let _ = s.authorise("Kiwi Cafe", PAN, nzd(&format!("{}.00", 10 + i)));
    }
    let root = s.log().root();
    assert_eq!(s.store().unwrap().log().root(), root, "store and log agree during the run");
    drop(s);

    let (reopened, report) = FileStore::open(&path).unwrap();
    assert_eq!(report.recovered as usize, reopened.log().len());
    assert_eq!(reopened.log().root(), root, "reopened root matches the run");
    let _ = std::fs::remove_file(&path);
}

#[test]
fn attach_refuses_a_store_that_already_has_entries() {
    let path = temp_path("nonempty");
    let _ = std::fs::remove_file(&path);
    {
        let (mut store, _) = FileStore::open(&path).unwrap();
        store
            .write(MemoryEntry::new(0, AgentId([0; 32]), SessionId([0; 16]), KIND_NOTE, b"x".to_vec()))
            .unwrap();
    }
    let (store, _) = FileStore::open(&path).unwrap();
    let mut s = Simulation::new(1, Faults::default(), default_policy());
    assert_eq!(
        s.attach_store(store).unwrap_err(),
        SimError::Persist("store is not empty".into())
    );
    let _ = std::fs::remove_file(&path);
}
