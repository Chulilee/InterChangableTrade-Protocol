#![cfg(test)]

use super::*;
use soroban_sdk::{
    testutils::{Address as _, Events},
    token, Address, Env, IntoVal, TryFromVal,
};

struct Fixture {
    env: Env,
    client: EscrowContractClient<'static>,
    contract_id: Address,
    buyer: Address,
    seller: Address,
    token: Address,
    token_admin: token::StellarAssetClient<'static>,
}

fn setup() -> Fixture {
    let env = Env::default();
    // The escrow contract (non-root) invokes the token contract, which in turn
    // requires auth from the buyer/seller: mock those non-root auths too.
    env.mock_all_auths_allowing_non_root_auth();

    let contract_id = env.register(EscrowContract, ());
    let client = EscrowContractClient::new(&env, &contract_id);

    let token_admin_addr = Address::generate(&env);
    let token_sac = env.register_stellar_asset_contract_v2(token_admin_addr);
    let token = token_sac.address();
    let token_admin = token::StellarAssetClient::new(&env, &token);

    let buyer = Address::generate(&env);
    let seller = Address::generate(&env);

    Fixture {
        env,
        client,
        contract_id,
        buyer,
        seller,
        token,
        token_admin,
    }
}

#[test]
fn fund_pulls_tokens_into_escrow() {
    let f = setup();
    f.token_admin.mint(&f.buyer, &500);
    let token_client = token::Client::new(&f.env, &f.token);

    f.client.fund(&1, &f.buyer, &f.seller, &f.token, &500);

    let e = f.client.get(&1);
    assert_eq!(e.amount, 500);
    assert_eq!(e.released, 0);
    assert_eq!(e.state, State::Funded);

    // The deposit actually moved: buyer paid, the contract holds the funds.
    assert_eq!(token_client.balance(&f.buyer), 0);
    assert_eq!(token_client.balance(&f.contract_id), 500);
}

#[test]
fn fund_invalid_amount_fails() {
    let f = setup();
    let res = f.client.try_fund(&1, &f.buyer, &f.seller, &f.token, &0);
    assert_eq!(res, Err(Ok(Error::InvalidAmount)));
}

#[test]
fn fund_duplicate_fails() {
    let f = setup();
    f.token_admin.mint(&f.buyer, &1000);
    f.client.fund(&1, &f.buyer, &f.seller, &f.token, &500);
    let res = f.client.try_fund(&1, &f.buyer, &f.seller, &f.token, &500);
    assert_eq!(res, Err(Ok(Error::EscrowExists)));
}

#[test]
fn fund_without_balance_fails_atomically() {
    let f = setup();
    // The buyer has no tokens: the token transfer traps.
    let res = f.client.try_fund(&1, &f.buyer, &f.seller, &f.token, &500);
    assert!(res.is_err());

    // Nothing was recorded: the failed transfer rolled the state write back.
    assert_eq!(f.client.try_get(&1), Err(Ok(Error::EscrowNotFound)));
}

#[test]
fn release_pays_seller() {
    let f = setup();
    f.token_admin.mint(&f.buyer, &500);
    f.client.fund(&1, &f.buyer, &f.seller, &f.token, &500);

    let e = f.client.release(&1);
    assert_eq!(e.state, State::Released);
    assert_eq!(e.released, 500);

    // The funds left the contract and landed with the seller.
    let token_client = token::Client::new(&f.env, &f.token);
    assert_eq!(token_client.balance(&f.seller), 500);
    assert_eq!(token_client.balance(&f.buyer), 0);
    assert_eq!(token_client.balance(&f.contract_id), 0);
}

#[test]
fn refund_returns_to_buyer() {
    let f = setup();
    f.token_admin.mint(&f.buyer, &500);
    f.client.fund(&1, &f.buyer, &f.seller, &f.token, &500);

    let e = f.client.refund(&1);
    assert_eq!(e.state, State::Refunded);
    assert_eq!(e.released, 0);

    // The funds came back to the buyer; the contract holds nothing.
    let token_client = token::Client::new(&f.env, &f.token);
    assert_eq!(token_client.balance(&f.buyer), 500);
    assert_eq!(token_client.balance(&f.seller), 0);
    assert_eq!(token_client.balance(&f.contract_id), 0);
}

#[test]
fn release_twice_fails() {
    let f = setup();
    f.token_admin.mint(&f.buyer, &500);
    f.client.fund(&1, &f.buyer, &f.seller, &f.token, &500);
    f.client.release(&1);
    let res = f.client.try_release(&1);
    assert_eq!(res, Err(Ok(Error::NotFunded)));
}

#[test]
fn get_missing_fails() {
    let f = setup();
    assert_eq!(f.client.try_get(&42), Err(Ok(Error::EscrowNotFound)));
}

#[test]
fn fund_rejects_zero_trade_id() {
    let f = setup();
    f.token_admin.mint(&f.buyer, &500);

    let res = f.client.try_fund(&0, &f.buyer, &f.seller, &f.token, &500);
    assert_eq!(res, Err(Ok(Error::InvalidTradeId)));

    // No escrow record should be created for an invalid trade id.
    assert_eq!(f.client.try_get(&0), Err(Ok(Error::EscrowNotFound)));
}

#[test]
fn two_partial_releases_then_residual_release() {
    let f = setup();
    f.token_admin.mint(&f.buyer, &1000);
    let token_client = token::Client::new(&f.env, &f.token);

    f.client.fund(&7, &f.buyer, &f.seller, &f.token, &1000);

    // Lot 1: release 300 of 1000.
    let after_lot1 = f.client.release_partial(&7, &300);
    // Capture events right after `release_partial` (subsequent contract calls reset `env.events().all()`).
    let events_lot1 = f.env.events().all();
    assert_eq!(after_lot1.amount, 1000);
    assert_eq!(after_lot1.released, 300);
    assert_eq!(after_lot1.state, State::Funded);
    assert_eq!(token_client.balance(&f.seller), 300);
    assert_eq!(token_client.balance(&f.contract_id), 700);

    // Verify partial release event payload `(trade_id, amount, released_total)`.
    let (_, topics, data) = events_lot1.last().unwrap();
    let expected_topics = (EVT_PARTIAL_RELEASED, 7u64).into_val(&f.env);
    assert_eq!(topics, expected_topics);
    let decoded = <(u64, i128, i128)>::try_from_val(&f.env, &data).unwrap();
    assert_eq!(decoded, (7u64, 300i128, 300i128));

    // Lot 2: release another 450 (cumulative 750 of 1000).
    let after_lot2 = f.client.release_partial(&7, &450);
    let events_lot2 = f.env.events().all();
    assert_eq!(after_lot2.released, 750);
    assert_eq!(after_lot2.state, State::Funded);
    assert_eq!(token_client.balance(&f.seller), 750);
    assert_eq!(token_client.balance(&f.contract_id), 250);

    let (_, _, data2) = events_lot2.last().unwrap();
    let decoded2 = <(u64, i128, i128)>::try_from_val(&f.env, &data2).unwrap();
    assert_eq!(decoded2, (7u64, 450i128, 750i128));

    // Residual: full `release()` acts as release-remaining (250).
    let final_escrow = f.client.release(&7);
    assert_eq!(final_escrow.released, 1000);
    assert_eq!(final_escrow.state, State::Released);
    assert_eq!(token_client.balance(&f.seller), 1000);
    assert_eq!(token_client.balance(&f.contract_id), 0);

    // Stored escrow reflects the completed release.
    let fetched = f.client.get(&7);
    assert_eq!(fetched.released, 1000);
    assert_eq!(fetched.state, State::Released);

    // Subsequent release or refund attempts are rejected.
    assert_eq!(f.client.try_release(&7), Err(Ok(Error::NotFunded)));
    assert_eq!(
        f.client.try_release_partial(&7, &1),
        Err(Ok(Error::NotFunded))
    );
    assert_eq!(f.client.try_refund(&7), Err(Ok(Error::NotFunded)));
}

#[test]
fn partial_release_exact_remaining_transitions_to_released() {
    let f = setup();
    f.token_admin.mint(&f.buyer, &400);
    let token_client = token::Client::new(&f.env, &f.token);

    f.client.fund(&8, &f.buyer, &f.seller, &f.token, &400);
    let first = f.client.release_partial(&8, &150);
    assert_eq!(first.state, State::Funded);
    assert_eq!(first.released, 150);

    let done = f.client.release_partial(&8, &250);
    assert_eq!(done.state, State::Released);
    assert_eq!(done.released, 400);
    assert_eq!(token_client.balance(&f.seller), 400);
    assert_eq!(token_client.balance(&f.contract_id), 0);

    assert_eq!(
        f.client.try_release_partial(&8, &1),
        Err(Ok(Error::NotFunded))
    );
    assert_eq!(f.client.try_refund(&8), Err(Ok(Error::NotFunded)));
}

#[test]
fn over_release_and_non_positive_partial_release_rejected() {
    let f = setup();
    f.token_admin.mint(&f.buyer, &500);
    let token_client = token::Client::new(&f.env, &f.token);

    f.client.fund(&9, &f.buyer, &f.seller, &f.token, &500);
    f.client.release_partial(&9, &300);

    // Zero and negative amounts are rejected.
    assert_eq!(
        f.client.try_release_partial(&9, &0),
        Err(Ok(Error::InvalidAmount))
    );
    assert_eq!(
        f.client.try_release_partial(&9, &-50),
        Err(Ok(Error::InvalidAmount))
    );

    // Exceeding the 200 remaining is rejected without mutating state or balances.
    assert_eq!(
        f.client.try_release_partial(&9, &201),
        Err(Ok(Error::ExceedsRemaining))
    );
    let e = f.client.get(&9);
    assert_eq!(e.released, 300);
    assert_eq!(e.state, State::Funded);
    assert_eq!(token_client.balance(&f.seller), 300);
    assert_eq!(token_client.balance(&f.contract_id), 200);
}

#[test]
fn interleaved_refund_after_partial_release_rejected() {
    let f = setup();
    f.token_admin.mint(&f.buyer, &600);
    let token_client = token::Client::new(&f.env, &f.token);

    f.client.fund(&10, &f.buyer, &f.seller, &f.token, &600);
    f.client.release_partial(&10, &200);

    // Attempting to refund once partial releases have started is rejected.
    assert_eq!(
        f.client.try_refund(&10),
        Err(Ok(Error::AlreadyPartiallyReleased))
    );

    // State and balances remain intact so the remaining 400 can still be released.
    let e = f.client.get(&10);
    assert_eq!(e.state, State::Funded);
    assert_eq!(e.released, 200);
    assert_eq!(token_client.balance(&f.buyer), 0);
    assert_eq!(token_client.balance(&f.seller), 200);
    assert_eq!(token_client.balance(&f.contract_id), 400);

    let done = f.client.release(&10);
    assert_eq!(done.state, State::Released);
    assert_eq!(done.released, 600);
    assert_eq!(token_client.balance(&f.seller), 600);
    assert_eq!(token_client.balance(&f.contract_id), 0);

    // Post-release refund is also rejected.
    assert_eq!(f.client.try_refund(&10), Err(Ok(Error::NotFunded)));
}
