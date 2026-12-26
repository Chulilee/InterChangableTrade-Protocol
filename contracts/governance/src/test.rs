#![cfg(test)]

use super::*;
use soroban_sdk::{
    symbol_short,
    testutils::{Address as _, Events, Ledger},
    Address, Bytes, BytesN, Env, String,
};

fn setup() -> (Env, GovernanceClient<'static>, Address) {
    let env = Env::default();
    env.mock_all_auths();
    let contract_id = env.register(Governance, ());
    let client = GovernanceClient::new(&env, &contract_id);
    let admin = Address::generate(&env);
    client.initialize(&admin);
    (env, client, admin)
}

fn sha256_of(env: &Env, text: &str) -> BytesN<32> {
    let bytes = Bytes::from_slice(env, text.as_bytes());
    env.crypto().sha256(&bytes).into()
}

#[test]
fn full_lifecycle_create_vote_queue_execute() {
    let (env, client, _admin) = setup();

    let proposer = Address::generate(&env);
    let voter = Address::generate(&env);
    let caller = Address::generate(&env);
    let desc_text = "Adjust protocol fee parameter to 100 bps";
    let desc_hash = sha256_of(&env, desc_text);

    let proposal_id = client.propose(
        &proposer,
        &Some(String::from_str(&env, desc_text)),
        &desc_hash,
        &symbol_short!("fee"),
        &100,
        &10,
        &20,
        &5,
        &100,
        &150,
    );
    // `env.events().all()` returns only the most recent invocation's events,
    // so accumulate the count after each emitting call across the lifecycle.
    let mut total_events = env.events().all().len();

    env.ledger().set_timestamp(15);
    client.cast_vote(&proposal_id, &voter, &true, &200);
    total_events += env.events().all().len();
    env.ledger().set_timestamp(25);
    client.finalize(&proposal_id);

    let state = client.get_state(&proposal_id);
    assert_eq!(state, ProposalState::Succeeded);

    client.queue_execution(&proposal_id, &caller);
    total_events += env.events().all().len();
    env.ledger().set_timestamp(35);
    client.execute_proposal(&proposal_id, &caller);
    total_events += env.events().all().len();

    let metadata = client.get_proposal(&proposal_id);
    assert_eq!(metadata.value, 100);
    assert_eq!(
        metadata.description,
        Some(String::from_str(&env, desc_text))
    );
    assert_eq!(metadata.description_hash, desc_hash);
    let executed_state = client.get_state(&proposal_id);
    assert_eq!(executed_state, ProposalState::Executed);
    assert_eq!(client.get_parameter(&symbol_short!("fee")), Some(100));
    assert!(total_events >= 4);
}

#[test]
fn cancellation_path_marks_proposal_cancelled() {
    let (env, client, _admin) = setup();
    let proposer = Address::generate(&env);
    let desc_hash = sha256_of(&env, "Cancel limit update");

    let proposal_id = client.propose(
        &proposer,
        &Some(String::from_str(&env, "Cancel limit update")),
        &desc_hash,
        &symbol_short!("limit"),
        &50,
        &1,
        &5,
        &1,
        &50,
        &80,
    );
    client.cancel_proposal(&proposal_id, &proposer);
    let metadata = client.get_proposal(&proposal_id);
    assert!(metadata.canceled);
}

#[test]
fn timelock_prevents_execution_before_delay() {
    let (env, client, _admin) = setup();
    let proposer = Address::generate(&env);
    let voter = Address::generate(&env);
    let caller = Address::generate(&env);
    let desc_hash = sha256_of(&env, "Oracle delay update");

    let proposal_id = client.propose(
        &proposer,
        &None,
        &desc_hash,
        &symbol_short!("oracle"),
        &10,
        &1,
        &2,
        &2,
        &10,
        &20,
    );
    env.ledger().set_timestamp(1);
    client.cast_vote(&proposal_id, &voter, &true, &50);
    env.ledger().set_timestamp(3);
    client.finalize(&proposal_id);
    client.queue_execution(&proposal_id, &caller);

    let res = client.try_execute_proposal(&proposal_id, &caller);
    assert_eq!(res, Err(Ok(Error::TimelockNotElapsed)));
}

#[test]
fn invalid_quorum_and_threshold_rejected() {
    let (env, client, _admin) = setup();
    let proposer = Address::generate(&env);
    let desc_hash = sha256_of(&env, "Invalid quorum/threshold test");

    let res = client.try_propose(
        &proposer,
        &None,
        &desc_hash,
        &symbol_short!("param"),
        &10,
        &1,
        &2,
        &1,
        &0,
        &10,
    );
    assert_eq!(res, Err(Ok(Error::InvalidQuorum)));

    let res = client.try_propose(
        &proposer,
        &None,
        &desc_hash,
        &symbol_short!("param"),
        &10,
        &1,
        &2,
        &1,
        &10,
        &0,
    );
    assert_eq!(res, Err(Ok(Error::InvalidThreshold)));
}

#[test]
fn cast_vote_preserves_order_when_updating() {
    let (env, client, _admin) = setup();
    let proposer = Address::generate(&env);
    let voter1 = Address::generate(&env);
    let voter2 = Address::generate(&env);
    let voter3 = Address::generate(&env);
    let desc_hash = sha256_of(&env, "Vote order preservation test");

    let proposal_id = client.propose(
        &proposer,
        &None,
        &desc_hash,
        &symbol_short!("test"),
        &100,
        &10,
        &50,
        &5,
        &100,
        &150,
    );
    env.ledger().set_timestamp(20);

    // Cast votes in order: voter1, voter2, voter3
    client.cast_vote(&proposal_id, &voter1, &true, &100);
    client.cast_vote(&proposal_id, &voter2, &false, &200);
    client.cast_vote(&proposal_id, &voter3, &true, &150);

    // Get initial vote order
    let votes_before = client.get_votes(&proposal_id);
    let mut order_before: Vec<Address> = Vec::new(&env);
    for v in votes_before.iter() {
        order_before.push_back(v.voter.clone());
    }

    // Update voter2's vote (should stay in the same position)
    client.cast_vote(&proposal_id, &voter2, &true, &250);

    // Get vote order after update
    let votes_after = client.get_votes(&proposal_id);
    let mut order_after: Vec<Address> = Vec::new(&env);
    for v in votes_after.iter() {
        order_after.push_back(v.voter.clone());
    }

    // Vote order should be preserved: voter1, voter2, voter3
    assert_eq!(order_before, order_after);
    assert_eq!(order_after.len(), 3);
    assert_eq!(order_after.get(0).unwrap(), voter1.clone());
    assert_eq!(order_after.get(1).unwrap(), voter2.clone());
    assert_eq!(order_after.get(2).unwrap(), voter3.clone());

    // Verify voter2's updated vote
    let voter2_vote = votes_after.iter().find(|v| v.voter == voter2).unwrap();
    assert!(voter2_vote.support);
    assert_eq!(voter2_vote.weight, 250);
}

#[test]
fn cast_vote_updates_count_correctly() {
    let (env, client, _admin) = setup();
    let proposer = Address::generate(&env);
    let voter = Address::generate(&env);
    let desc_hash = sha256_of(&env, "Vote count test");

    let proposal_id = client.propose(
        &proposer,
        &None,
        &desc_hash,
        &symbol_short!("test"),
        &100,
        &10,
        &50,
        &5,
        &100,
        &150,
    );
    env.ledger().set_timestamp(20);

    // Initial vote
    client.cast_vote(&proposal_id, &voter, &true, &100);
    let votes = client.get_votes(&proposal_id);
    assert_eq!(votes.len(), 1);
    assert_eq!(votes.get(0).unwrap().weight, 100);

    // Update vote (should not change count)
    client.cast_vote(&proposal_id, &voter, &false, &200);
    let votes = client.get_votes(&proposal_id);
    assert_eq!(votes.len(), 1);
    assert_eq!(votes.get(0).unwrap().weight, 200);
    assert!(!votes.get(0).unwrap().support);

    // Update vote with same values (should not change anything)
    client.cast_vote(&proposal_id, &voter, &false, &200);
    let votes = client.get_votes(&proposal_id);
    assert_eq!(votes.len(), 1);
    assert_eq!(votes.get(0).unwrap().weight, 200);
}

#[test]
fn propose_rejects_invalid_time_range() {
    let (env, client, _admin) = setup();
    let proposer = Address::generate(&env);
    let desc_hash = sha256_of(&env, "Time range validation test");

    // end_time must be strictly greater than start_time.
    let equal = client.try_propose(
        &proposer,
        &None,
        &desc_hash,
        &symbol_short!("param"),
        &10,
        &10,
        &10,
        &1,
        &10,
        &10,
    );
    assert_eq!(equal, Err(Ok(Error::InvalidTimeRange)));

    let inverted = client.try_propose(
        &proposer,
        &None,
        &desc_hash,
        &symbol_short!("param"),
        &10,
        &20,
        &10,
        &1,
        &10,
        &10,
    );
    assert_eq!(inverted, Err(Ok(Error::InvalidTimeRange)));
}

#[test]
fn description_hash_round_trip_for_long_description() {
    let (env, client, _admin) = setup();
    let proposer = Address::generate(&env);

    // Full proposal text well over the legacy 32-byte Symbol limit, containing
    // spaces, punctuation, and mixed case.
    let full_text = "ICTP-012: Reduce protocol taker fee from 25 bps to 15 bps to improve orderbook liquidity depth across XLM/USDC pairs. Full rationale and impact analysis published off-chain at ipfs://bafybeigdyrzt5sfp7udm7hu76uh7y26nf3efuylqabf3oclgtqy55fbzdi.";
    assert!(full_text.len() > 32);
    let full_bytes = Bytes::from_slice(&env, full_text.as_bytes());
    let expected_hash: BytesN<32> = env.crypto().sha256(&full_bytes).into();

    // Case 1: Store both bounded human-readable summary and SHA-256 hash.
    let summary = String::from_str(
        &env,
        "ICTP-012: Reduce protocol taker fee from 25 bps to 15 bps",
    );
    let proposal_id = client.propose(
        &proposer,
        &Some(summary.clone()),
        &expected_hash,
        &symbol_short!("taker_fee"),
        &15,
        &10,
        &100,
        &60,
        &500,
        &1_000,
    );

    let metadata = client.get_proposal(&proposal_id);
    assert_eq!(metadata.description, Some(summary));
    assert_eq!(metadata.description_hash, expected_hash);
    assert_eq!(client.get_description_hash(&proposal_id), expected_hash);
    assert!(client.verify_description(&proposal_id, &full_bytes));

    let tampered = Bytes::from_slice(&env, b"ICTP-012: Increase protocol taker fee to 99 bps");
    assert!(!client.verify_description(&proposal_id, &tampered));

    // Case 2: Hash-only proposal (off-chain text, `description = None`).
    let hash_only_id = client.propose(
        &proposer,
        &None,
        &expected_hash,
        &symbol_short!("taker_fee"),
        &15,
        &10,
        &100,
        &60,
        &500,
        &1_000,
    );
    let hash_only_meta = client.get_proposal(&hash_only_id);
    assert_eq!(hash_only_meta.description, None);
    assert_eq!(hash_only_meta.description_hash, expected_hash);
    assert!(client.verify_description(&hash_only_id, &full_bytes));
}

#[test]
fn propose_enforces_max_description_bytes_bound() {
    let (env, client, _admin) = setup();
    let proposer = Address::generate(&env);

    // Exactly MAX_DESCRIPTION_BYTES (1024) must succeed.
    let max_bytes = [b'a'; MAX_DESCRIPTION_BYTES as usize];
    let max_str = core::str::from_utf8(&max_bytes).unwrap();
    let max_hash = sha256_of(&env, max_str);

    let ok_id = client.propose(
        &proposer,
        &Some(String::from_str(&env, max_str)),
        &max_hash,
        &symbol_short!("fee"),
        &20,
        &1,
        &10,
        &5,
        &10,
        &20,
    );
    let stored = client.get_proposal(&ok_id);
    assert_eq!(stored.description.unwrap().len(), MAX_DESCRIPTION_BYTES);
    assert_eq!(stored.description_hash, max_hash);

    // MAX_DESCRIPTION_BYTES + 1 (1025) must be rejected.
    let oversized_bytes = [b'a'; (MAX_DESCRIPTION_BYTES + 1) as usize];
    let oversized_str = core::str::from_utf8(&oversized_bytes).unwrap();
    let oversized_hash = sha256_of(&env, oversized_str);

    let err = client.try_propose(
        &proposer,
        &Some(String::from_str(&env, oversized_str)),
        &oversized_hash,
        &symbol_short!("fee"),
        &20,
        &1,
        &10,
        &5,
        &10,
        &20,
    );
    assert_eq!(err, Err(Ok(Error::DescriptionTooLong)));
}

#[test]
fn propose_rejects_zero_description_hash() {
    let (env, client, _admin) = setup();
    let proposer = Address::generate(&env);
    let zero_hash = BytesN::from_array(&env, &[0u8; 32]);

    let err = client.try_propose(
        &proposer,
        &Some(String::from_str(&env, "Missing hash")),
        &zero_hash,
        &symbol_short!("fee"),
        &20,
        &1,
        &10,
        &5,
        &10,
        &20,
    );
    assert_eq!(err, Err(Ok(Error::InvalidDescriptionHash)));
}
