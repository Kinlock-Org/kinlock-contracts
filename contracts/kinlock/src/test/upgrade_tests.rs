//! `propose_upgrade`/`upgrade` with a real compiled contract: admin-only, explicit auth,
//! a 7-day timelock, and state survives. Rows: M1-32, M1-12.
//!
//! Needs the release WASM: run `stellar contract build` (or
//! `cargo build --release --target wasm32v1-none -p kinlock`) before `cargo test`.
//! CI builds it first.

use super::{Setup, DAY, T0};
use crate::constants::{MIN_AMOUNT, STORAGE_VERSION, UPGRADE_TIMELOCK_SECS};
use crate::errors::Error;
use crate::storage;
use crate::types::LockState;
use soroban_sdk::testutils::{
    Address as _, AuthorizedFunction, AuthorizedInvocation, MockAuth, MockAuthInvoke,
};
use soroban_sdk::{Address, BytesN, IntoVal, Symbol};

const KINLOCK_WASM: &[u8] = include_bytes!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../target/wasm32v1-none/release/kinlock.wasm"
));

fn upload(s: &Setup) -> BytesN<32> {
    s.env.deployer().upload_contract_wasm(KINLOCK_WASM)
}

#[test]
fn admin_upgrade_requires_admin_and_keeps_state() {
    let s = Setup::new();
    let f = s.standard_lock();
    let config_before = s.config();
    let payee_before = s.client.get_payee(&f.payee_id);
    let lock_before = s.lock(f.id);
    let hash = upload(&s);

    s.client.propose_upgrade(&hash);
    s.set_time(T0 + UPGRADE_TIMELOCK_SECS);
    s.client.upgrade(&hash);

    assert_eq!(
        s.env.auths(),
        std::vec![(
            s.admin.clone(),
            AuthorizedInvocation {
                function: AuthorizedFunction::Contract((
                    s.client.address.clone(),
                    Symbol::new(&s.env, "upgrade"),
                    (hash.clone(),).into_val(&s.env),
                )),
                sub_invocations: std::vec![],
            }
        )]
    );

    // The upgraded (WASM) contract serves the same state and keeps working.
    assert_eq!(s.config(), config_before);
    assert_eq!(s.client.get_payee(&f.payee_id), payee_before);
    assert_eq!(s.lock(f.id), lock_before);
    let version = s
        .env
        .as_contract(&s.client.address, || storage::read_storage_version(&s.env));
    assert_eq!(version, Some(STORAGE_VERSION));

    s.set_time(T0 + UPGRADE_TIMELOCK_SECS + DAY);
    s.client.release(&f.id, &0);
    assert_eq!(s.balance(&f.token, &f.payout), MIN_AMOUNT);
    assert_eq!(s.lock(f.id).state, LockState::Open);
}

#[test]
fn upgrade_needs_a_proposal_and_waits_out_the_timelock() {
    let s = Setup::new();
    let hash = upload(&s);

    // Nothing proposed.
    assert_eq!(
        s.client.try_upgrade(&hash),
        Err(Ok(Error::UpgradeNotProposed))
    );

    s.client.propose_upgrade(&hash);
    // One second before the timelock elapses is still too early.
    s.set_time(T0 + UPGRADE_TIMELOCK_SECS - 1);
    assert_eq!(
        s.client.try_upgrade(&hash),
        Err(Ok(Error::UpgradeTimelockActive))
    );

    s.set_time(T0 + UPGRADE_TIMELOCK_SECS);
    s.client.upgrade(&hash);
}

#[test]
fn upgrade_only_applies_the_proposed_hash() {
    let s = Setup::new();
    let proposed = upload(&s);
    // A hash that was never proposed (uploads are content-addressed, so a second upload of
    // the same WASM would be the same hash).
    let other = BytesN::from_array(&s.env, &[7u8; 32]);

    s.client.propose_upgrade(&proposed);
    s.set_time(T0 + UPGRADE_TIMELOCK_SECS);
    // A different hash is not an authorization to apply this one.
    assert_eq!(
        s.client.try_upgrade(&other),
        Err(Ok(Error::UpgradeNotProposed))
    );

    s.client.upgrade(&proposed);
}

#[test]
fn cancelled_upgrade_never_applies() {
    let s = Setup::new();
    let hash = upload(&s);
    let lock = s.standard_lock();

    s.client.propose_upgrade(&hash);
    s.client.cancel_upgrade();
    s.set_time(T0 + UPGRADE_TIMELOCK_SECS);
    assert_eq!(
        s.client.try_upgrade(&hash),
        Err(Ok(Error::UpgradeNotProposed))
    );

    // Cancelling the upgrade changed nothing else, and locks still work.
    assert_eq!(s.lock(lock.id).released, 0);
    s.client.release(&lock.id, &0);
}

#[test]
fn upgrade_signed_by_non_admin_fails() {
    let s = Setup::new();
    let f = s.standard_lock();
    let hash = upload(&s);
    s.client.propose_upgrade(&hash);
    s.set_time(T0 + UPGRADE_TIMELOCK_SECS);

    let intruder = Address::generate(&s.env);
    let invoke = MockAuthInvoke {
        contract: &s.client.address,
        fn_name: "upgrade",
        args: (hash.clone(),).into_val(&s.env),
        sub_invokes: &[],
    };

    let result = s
        .client
        .mock_auths(&[MockAuth {
            address: &intruder,
            invoke: &invoke,
        }])
        .try_upgrade(&hash);

    assert!(matches!(result, Err(Err(_))));
    // Unchanged and still working.
    assert_eq!(s.lock(f.id).released, 0);
    s.set_time(T0 + UPGRADE_TIMELOCK_SECS + DAY);
    s.client.release(&f.id, &0);
}
