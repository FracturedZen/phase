//! Star Athlete (SNC) — {1}{R}{R}, Creature — Human Warrior, 3/2. Full
//! printed Oracle text:
//!
//! "Menace
//!  Whenever this creature attacks, choose up to one target nonland
//!  permanent. Its controller may sacrifice it. If they don't, this creature
//!  deals 5 damage to that player.
//!  Blitz {3}{R}"
//!
//! Issue #8841: when the chosen permanent belongs to an opponent, the "may"
//! was offered to Star Athlete's controller instead of the permanent's
//! controller. CR 608.2d: when an effect offers a choice and names the player
//! who makes it, that player makes the choice — here "its controller", the
//! chosen permanent's controller (CR 701.21a: only a permanent's controller
//! can sacrifice it).

use crate::support::shared_card_db;
use engine::game::combat::AttackTarget;
use engine::game::scenario::{GameRunner, GameScenario, P0, P1};
use engine::game::scenario_db::GameScenarioDbExt;
use engine::types::actions::GameAction;
use engine::types::game_state::WaitingFor;
use engine::types::identifiers::ObjectId;
use engine::types::phase::Phase;
use engine::types::player::PlayerId;
use engine::types::zones::Zone;
use engine::types::TargetRef;

/// P0 controls Star Athlete; P1 controls a printed Sol Ring, the permanent
/// the attack trigger will choose.
fn board() -> (GameRunner, ObjectId, ObjectId) {
    let db = shared_card_db().expect("integration card fixture must load");
    let mut scenario = GameScenario::new();
    scenario.at_phase(Phase::Untap);
    let athlete = scenario.add_real_card(P0, "Star Athlete", Zone::Battlefield, db);
    let ring = scenario.add_real_card(P1, "Sol Ring", Zone::Battlefield, db);
    scenario.with_library_top(P0, &["Island", "Island"]);
    (scenario.build(), athlete, ring)
}

/// Attacks P1 with Star Athlete, chooses `target`, and answers every
/// optional-sacrifice offer with `accept`. Returns who each offer went to.
fn drive(
    runner: &mut GameRunner,
    athlete: ObjectId,
    target: ObjectId,
    accept: bool,
) -> Vec<PlayerId> {
    runner.advance_to_combat();
    runner
        .declare_attackers(&[(athlete, AttackTarget::Player(P1))])
        .expect("P0 attacks with Star Athlete");
    let mut offers = Vec::new();
    for _ in 0..40 {
        match runner.state().waiting_for.clone() {
            WaitingFor::TriggerTargetSelection { .. } => {
                runner
                    .act(GameAction::ChooseTarget {
                        target: Some(TargetRef::Object(target)),
                    })
                    .expect("choose the opponent's permanent");
            }
            WaitingFor::OptionalEffectChoice { player, .. } => {
                offers.push(player);
                runner
                    .act(GameAction::DecideOptionalEffect { accept })
                    .expect("answer the sacrifice offer");
            }
            WaitingFor::OrderTriggers { .. } => {
                engine::game::triggers::drain_order_triggers_with_identity(runner.state_mut());
            }
            WaitingFor::Priority { .. } => {
                if runner.state().stack.is_empty() {
                    break;
                }
                runner.act(GameAction::PassPriority).expect("pass priority");
            }
            other => panic!("unexpected prompt while driving Star Athlete: {other:?}"),
        }
    }
    offers
}

/// CR 608.2d + CR 701.21a: the opponent who controls the chosen permanent is
/// asked; declining means "If they don't" deals 5 damage to that player.
#[test]
fn star_athlete_offers_sacrifice_to_opponent_controller_and_decline_damages_them() {
    let (mut runner, athlete, ring) = board();
    let offers = drive(&mut runner, athlete, ring, false);

    assert_eq!(
        offers,
        vec![P1],
        "the chosen permanent's controller (P1) is asked"
    );
    assert!(
        runner.state().battlefield.contains(&ring),
        "declined: Sol Ring stays"
    );
    assert_eq!(
        runner.state().players[1].life,
        15,
        "declined: 5 damage to P1"
    );
    assert_eq!(runner.state().players[0].life, 20);
    assert!(runner.state().stack.is_empty());
}

/// Accepting the offer sacrifices the opponent's permanent and skips the damage.
#[test]
fn star_athlete_opponent_accepts_sacrifice_and_takes_no_damage() {
    let (mut runner, athlete, ring) = board();
    let offers = drive(&mut runner, athlete, ring, true);

    assert_eq!(offers, vec![P1]);
    assert_eq!(runner.state().objects[&ring].zone, Zone::Graveyard);
    assert_eq!(runner.state().players[1].life, 20, "sacrificed: no damage");
    assert_eq!(runner.state().players[0].life, 20);
    assert!(runner.state().stack.is_empty());
}
