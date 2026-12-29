//! #9600: "that player controls" names the player the same ability targets.
//!
//! Jovial Evil: "Jovial Evil deals X damage to target opponent, where X is twice
//! the number of white creatures that player controls."
//! Oriss, Samite Guardian: "Grandeur — Discard another card named Oriss, Samite
//! Guardian: Target player can't cast spells this turn, and creatures that
//! player controls can't attack this turn."

use std::sync::Arc;

use engine::game::casting::can_cast_object_now;
use engine::game::combat::{creature_cant_attack, validate_attackers, AttackTarget};
use engine::game::scenario::{GameRunner, GameScenario, P0, P1};
use engine::types::ability::{
    AbilityCost, Effect, GameRestriction, ProhibitedActivity, RestrictionPlayerScope, TargetRef,
};
use engine::types::actions::GameAction;
use engine::types::game_state::{CastPaymentMode, WaitingFor};
use engine::types::identifiers::ObjectId;
use engine::types::mana::{ManaColor, ManaCost};
use engine::types::phase::Phase;
use engine::types::player::PlayerId;

const JOVIAL_EVIL: &str = "Jovial Evil deals X damage to target opponent, where X is twice the number of white creatures that player controls.";
const ORISS: &str = "{T}: Prevent all damage that would be dealt to target creature this turn.\nGrandeur — Discard another card named Oriss, Samite Guardian: Target player can't cast spells this turn, and creatures that player controls can't attack this turn.";

fn white_creature(scenario: &mut GameScenario, owner: PlayerId, name: &str) -> ObjectId {
    scenario
        .add_creature(owner, name, 1, 1)
        .with_color(vec![ManaColor::White])
        .id()
}

/// Assert exactly one player target slot and announce the given target for it.
fn choose_only_player_target(runner: &mut GameRunner, legal: &[PlayerId], target: PlayerId) {
    let WaitingFor::TargetSelection {
        player: P0,
        target_slots,
        ..
    } = &runner.state().waiting_for
    else {
        panic!(
            "expected a player target prompt, got {:?}",
            runner.state().waiting_for
        );
    };
    assert_eq!(
        target_slots.len(),
        1,
        "exactly one target player is chosen: {target_slots:?}"
    );
    let mut offered = target_slots[0].legal_targets.clone();
    offered.sort_by_key(|t| match t {
        TargetRef::Player(p) => p.0,
        TargetRef::Object(_) => panic!("only players may be targeted: {t:?}"),
    });
    let expected: Vec<_> = legal.iter().copied().map(TargetRef::Player).collect();
    assert_eq!(offered, expected);
    runner
        .act(GameAction::SelectTargets {
            targets: vec![TargetRef::Player(target)],
        })
        .expect("announce the target player");
    assert_eq!(runner.state().stack.len(), 1);
}

fn finish(runner: &mut GameRunner) {
    runner.advance_until_stack_empty();
    assert!(runner.state().stack.is_empty());
    assert!(
        matches!(runner.state().waiting_for, WaitingFor::Priority { .. }),
        "no further choice is asked: {:?}",
        runner.state().waiting_for
    );
}

/// CR 107.3c + CR 115.1a + CR 608.2c + CR 608.2h: X is twice the number of white
/// creatures the targeted opponent controls, not the caster's or a bystander's.
#[test]
fn jovial_evil_deals_twice_the_target_opponents_white_creatures() {
    let mut scenario = GameScenario::new_n_player(3, 42);
    let target = PlayerId(2);
    scenario.at_phase(Phase::PreCombatMain);
    let spell = scenario
        .add_spell_to_hand_from_oracle(P0, "Jovial Evil", false, JOVIAL_EVIL)
        .id();
    white_creature(&mut scenario, P0, "Caster's white creature");
    for i in 0..4 {
        white_creature(
            &mut scenario,
            P1,
            &format!("Bystander's white creature {i}"),
        );
    }
    for i in 0..3 {
        white_creature(
            &mut scenario,
            target,
            &format!("Target's white creature {i}"),
        );
    }
    scenario
        .add_creature(target, "Target's green creature", 2, 2)
        .with_color(vec![ManaColor::Green]);
    scenario
        .add_enchantment_from_oracle(target, "Target's white enchantment", "")
        .with_color(vec![ManaColor::White]);
    let mut runner = scenario.build();

    runner
        .act(GameAction::CastSpell {
            object_id: spell,
            card_id: runner.state().objects[&spell].card_id,
            targets: vec![],
            payment_mode: CastPaymentMode::Auto,
        })
        .expect("begin casting Jovial Evil");
    choose_only_player_target(&mut runner, &[P1, target], target);
    finish(&mut runner);

    assert_eq!(runner.state().players[2].life, 14, "2 x 3 white creatures");
    assert_eq!(runner.state().players[0].life, 20);
    assert_eq!(runner.state().players[1].life, 20);
}

struct OrissBoard {
    runner: GameRunner,
    oriss: ObjectId,
    grandeur: usize,
    creatures: [ObjectId; 3],
    instants: [ObjectId; 3],
}

fn oriss_board() -> OrissBoard {
    let mut scenario = GameScenario::new_n_player(3, 42);
    scenario.at_phase(Phase::PreCombatMain);
    let oriss = scenario
        .add_creature_from_oracle(P0, "Oriss, Samite Guardian", 1, 3, ORISS)
        .id();
    let seats = [P0, P1, PlayerId(2)];
    let creatures = seats.map(|seat| {
        scenario
            .add_creature(seat, &format!("Creature of seat {}", seat.0), 2, 2)
            .id()
    });
    let instants = seats.map(|seat| {
        scenario
            .add_spell_to_hand_from_oracle(seat, "Free Instant", true, "You gain 1 life.")
            .with_mana_cost(ManaCost::generic(0))
            .id()
    });
    let mut runner = scenario.build();

    let object = runner.state_mut().objects.get_mut(&oriss).expect("Oriss");
    let mut abilities = object.abilities.to_vec();
    let grandeur = abilities
        .iter()
        .position(|ability| matches!(ability.effect.as_ref(), Effect::AddRestriction { .. }))
        .expect("Oriss's Grandeur ability parses as a cast restriction");
    // The comma in the printed Grandeur cost's card name is a separate,
    // pre-existing cost-parsing gap. Pay a tap instead so the printed effect
    // runs unchanged.
    abilities[grandeur].cost = Some(AbilityCost::Tap);
    object.abilities = Arc::new(abilities);
    object.base_abilities = Arc::clone(&object.abilities);

    OrissBoard {
        runner,
        oriss,
        grandeur,
        creatures,
        instants,
    }
}

fn activate_oriss(board: &mut OrissBoard, target: PlayerId) {
    for &creature in &board.creatures {
        assert!(!creature_cant_attack(board.runner.state(), creature));
    }
    board
        .runner
        .act(GameAction::ActivateAbility {
            source_id: board.oriss,
            ability_index: board.grandeur,
            payment_mode: CastPaymentMode::Auto,
        })
        .expect("activate Oriss's Grandeur ability");
    choose_only_player_target(&mut board.runner, &[P0, P1, PlayerId(2)], target);
    finish(&mut board.runner);

    let state = board.runner.state();
    let restricted: Vec<_> = state
        .restrictions
        .iter()
        .filter_map(|restriction| match restriction {
            GameRestriction::ProhibitActivity {
                affected_players: RestrictionPlayerScope::SpecificPlayer(player),
                activity: ProhibitedActivity::CastSpells { spell_filter: None },
                ..
            } => Some(*player),
            _ => None,
        })
        .collect();
    assert_eq!(restricted, vec![target]);
    for (seat, (&creature, &instant)) in board.creatures.iter().zip(&board.instants).enumerate() {
        let player = PlayerId(seat as u8);
        assert_eq!(
            creature_cant_attack(state, creature),
            player == target,
            "seat {seat}'s creature can't attack only if that seat was targeted"
        );
        assert_eq!(
            can_cast_object_now(state, player, instant),
            player != target,
            "seat {seat} can't cast spells only if that seat was targeted"
        );
    }
}

/// CR 115.1c + CR 608.2c + CR 508.1c + CR 101.2: Oriss targets one player; that
/// player can't cast spells and only that player's creatures can't attack.
#[test]
fn oriss_stops_only_the_targeted_players_creatures_from_attacking() {
    let mut board = oriss_board();
    activate_oriss(&mut board, PlayerId(2));
    assert!(!creature_cant_attack(board.runner.state(), board.oriss));

    // The untargeted caster still attacks normally this turn.
    board.runner.advance_to_combat();
    let attacker = board.creatures[0];
    board
        .runner
        .declare_attackers(&[(attacker, AttackTarget::Player(P1))])
        .expect("the untargeted caster's creature can attack");
}

/// CR 115.1c + CR 508.1c: targeting yourself with Oriss bars your own creatures
/// from the attack declaration.
#[test]
fn oriss_targeting_its_controller_bars_their_attack_declaration() {
    let mut board = oriss_board();
    activate_oriss(&mut board, P0);
    let attacker = board.creatures[0];
    board.runner.advance_to_combat();
    assert!(
        validate_attackers(board.runner.state(), &[attacker]).is_err(),
        "the targeted player's creature is not a legal attacker"
    );
}
