//! CR 603.4 + CR 603.10a + CR 608.2k + CR 118.12 + CR 110.2 (issue #9620):
//! Magnanimous Magistrate's dies trigger checks the dying creature's mana value
//! (>= 1), removes that many reprieve counters from itself as an optional cost,
//! and returns the dead creature card to the battlefield under its owner's control.

use crate::game::scenario::{GameRunner, GameScenario, P0, P1};
use crate::types::actions::GameAction;
use crate::types::counter::CounterType;
use crate::types::game_state::WaitingFor;
use crate::types::identifiers::ObjectId;
use crate::types::mana::{ManaCost, ManaCostShard};
use crate::types::phase::Phase;
use crate::types::player::PlayerId;
use crate::types::zones::Zone;

const MAGISTRATE_ORACLE: &str = "This creature enters with five reprieve counters on it.
Whenever another nontoken creature you control dies, if its mana value was 1 or greater, you may remove that many reprieve counters from this creature. If you do, return that card to the battlefield under its owner's control.";

fn reprieve_counter() -> CounterType {
    CounterType::Generic("reprieve".to_string())
}

fn reprieve_count(runner: &GameRunner, id: ObjectId) -> u32 {
    runner
        .state()
        .objects
        .get(&id)
        .and_then(|o| {
            o.counters(crate::game::object_reads::Reader::Ability)
                .get(&reprieve_counter())
                .copied()
        })
        .unwrap_or(0)
}

fn kill_creature(runner: &mut GameRunner, id: ObjectId) {
    let mut events = Vec::new();
    crate::game::zones::move_to_zone(runner.state_mut(), id, Zone::Graveyard, &mut events);
    crate::game::triggers::process_triggers(runner.state_mut(), &events);
}

fn resolve_top_of_stack(runner: &mut GameRunner) {
    for _ in 0..8 {
        if !matches!(runner.state().waiting_for, WaitingFor::Priority { .. }) {
            return;
        }
        if runner.state().stack.is_empty() {
            return;
        }
        runner
            .act(GameAction::PassPriority)
            .expect("passing priority to resolve trigger");
    }
}

fn setup_magistrate(
    initial_reprieve: u32,
    victim_owner: PlayerId,
    victim_controller: PlayerId,
    victim_mv: u32,
    victim_is_token: bool,
) -> (GameRunner, ObjectId, ObjectId) {
    let mut scenario = GameScenario::new();
    scenario.at_phase(Phase::PreCombatMain);
    let magistrate = scenario
        .add_creature_from_oracle(P0, "Magnanimous Magistrate", 3, 4, MAGISTRATE_ORACLE)
        .id();
    let victim = {
        let mut b = scenario.add_creature(victim_controller, "Test Victim", 2, 2);
        if victim_mv > 0 {
            b.with_mana_cost(ManaCost::Cost {
                shards: vec![ManaCostShard::White],
                generic: victim_mv - 1,
            });
        } else {
            b.with_mana_cost(ManaCost::Cost {
                shards: vec![],
                generic: 0,
            });
        }
        b.id()
    };
    if initial_reprieve > 0 {
        scenario.with_counter(magistrate, reprieve_counter(), initial_reprieve);
    }
    let mut runner = scenario.build();
    if victim_owner != victim_controller {
        runner.state_mut().objects.get_mut(&victim).unwrap().owner = victim_owner;
    }
    if victim_is_token {
        runner
            .state_mut()
            .objects
            .get_mut(&victim)
            .unwrap()
            .is_token = true;
    }
    (runner, magistrate, victim)
}

#[test]
fn magistrate_removes_mana_value_reprieve_counters_and_returns_died_creature() {
    let (mut runner, magistrate, victim) = setup_magistrate(5, P0, P0, 2, false);
    kill_creature(&mut runner, victim);
    assert_eq!(runner.state().stack.len(), 1, "dies trigger must stack");
    resolve_top_of_stack(&mut runner);
    let WaitingFor::OptionalEffectChoice { player, .. } = runner.state().waiting_for.clone() else {
        panic!(
            "expected optional counter removal prompt, got {:?}",
            runner.state().waiting_for
        );
    };
    assert_eq!(player, P0);
    runner
        .act(GameAction::DecideOptionalEffect { accept: true })
        .expect("accepting reprieve counter removal");
    assert_eq!(
        reprieve_count(&runner, magistrate),
        3,
        "must remove MV (2) reprieve counters"
    );
    assert_eq!(
        runner.state().objects.get(&magistrate).map(|o| o.zone),
        Some(Zone::Battlefield),
        "Magistrate stays on battlefield"
    );
    assert_eq!(
        runner
            .state()
            .objects
            .get(&victim)
            .map(|o| (o.zone, o.controller)),
        Some((Zone::Battlefield, P0)),
        "died creature must return to the battlefield under its owner's control"
    );
}

#[test]
fn magistrate_does_not_trigger_when_died_creature_has_mana_value_zero() {
    let (mut runner, magistrate, victim) = setup_magistrate(5, P0, P0, 0, false);
    kill_creature(&mut runner, victim);
    assert!(
        runner.state().stack.is_empty(),
        "CR 603.4: intervening-if MV >= 1 must prevent trigger for MV 0 creature"
    );
    assert_eq!(reprieve_count(&runner, magistrate), 5);
    assert_eq!(
        runner.state().objects.get(&victim).map(|o| o.zone),
        Some(Zone::Graveyard)
    );
}

#[test]
fn magistrate_cannot_pay_partial_reprieve_counters_for_higher_mana_value() {
    let (mut runner, magistrate, victim) = setup_magistrate(2, P0, P0, 3, false);
    kill_creature(&mut runner, victim);
    assert_eq!(runner.state().stack.len(), 1);
    resolve_top_of_stack(&mut runner);
    assert!(
        matches!(runner.state().waiting_for, WaitingFor::Priority { .. }),
        "CR 118.12 + CR 118.3: with 2 reprieve counters and MV 3, optional cost is infeasible and must not prompt, got {:?}",
        runner.state().waiting_for
    );
    assert_eq!(
        reprieve_count(&runner, magistrate),
        2,
        "must not partially remove reprieve counters"
    );
    assert_eq!(
        runner.state().objects.get(&victim).map(|o| o.zone),
        Some(Zone::Graveyard),
        "creature must stay in graveyard when cost cannot be paid in full"
    );
}

#[test]
fn magistrate_returns_stolen_creature_under_its_owners_control() {
    let (mut runner, magistrate, victim) = setup_magistrate(5, P1, P0, 2, false);
    kill_creature(&mut runner, victim);
    assert_eq!(runner.state().stack.len(), 1);
    resolve_top_of_stack(&mut runner);
    runner
        .act(GameAction::DecideOptionalEffect { accept: true })
        .expect("accepting reprieve counter removal");
    assert_eq!(reprieve_count(&runner, magistrate), 3);
    assert_eq!(
        runner
            .state()
            .objects
            .get(&victim)
            .map(|o| (o.zone, o.controller, o.owner)),
        Some((Zone::Battlefield, P1, P1)),
        "CR 110.2: creature must return under its owner's (P1's) control"
    );
}

#[test]
fn magistrate_decline_keeps_counters_and_leaves_creature_in_graveyard() {
    let (mut runner, magistrate, victim) = setup_magistrate(5, P0, P0, 2, false);
    kill_creature(&mut runner, victim);
    resolve_top_of_stack(&mut runner);
    runner
        .act(GameAction::DecideOptionalEffect { accept: false })
        .expect("declining reprieve counter removal");
    assert_eq!(reprieve_count(&runner, magistrate), 5);
    assert_eq!(
        runner.state().objects.get(&victim).map(|o| o.zone),
        Some(Zone::Graveyard)
    );
}

#[test]
fn magistrate_does_not_trigger_for_token_creature() {
    let (mut runner, magistrate, victim) = setup_magistrate(5, P0, P0, 2, true);
    kill_creature(&mut runner, victim);
    assert!(
        runner.state().stack.is_empty(),
        "token creature must not trigger 'another nontoken creature'"
    );
    assert_eq!(reprieve_count(&runner, magistrate), 5);
}
