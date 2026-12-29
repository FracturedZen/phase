//! Issue #9607 — Nettling Nuisance singular "The token is goaded …" after a
//! with-"…" grant must chain as a permanent goad on LastCreated.

use engine::parser::oracle::parse_oracle_text;
use engine::types::ability::{ContinuousModification, Duration, Effect, TargetFilter};
use engine::types::statics::StaticMode;

const NETTLING_NUISANCE: &str = "Whenever one or more Faeries you control deal combat damage to a player, that player creates a 4/2 red Pirate creature token with \"This token can't block.\" The token is goaded for the rest of the game.";

#[test]
fn nettling_nuisance_goads_created_token() {
    let parsed = parse_oracle_text(
        NETTLING_NUISANCE,
        "Nettling Nuisance",
        &[],
        &["Creature".to_string()],
        &["Faerie".to_string()],
    );
    let execute = parsed.triggers[0].execute.as_deref().expect("trigger body");
    assert!(
        matches!(*execute.effect, Effect::Token { .. }),
        "expected Token head, got {:?}",
        execute.effect
    );
    let sub = execute
        .sub_ability
        .as_deref()
        .expect("goad sub_ability must be present (#9607)");
    match &*sub.effect {
        Effect::GenericEffect {
            static_abilities,
            duration,
            target,
            end_cost: _,
        } => {
            assert_eq!(*target, Some(TargetFilter::LastCreated));
            assert_eq!(*duration, Some(Duration::Permanent));
            assert!(
                static_abilities[0].modifications.iter().any(|m| matches!(
                    m,
                    ContinuousModification::AddStaticMode {
                        mode: StaticMode::Goaded
                    }
                )),
                "expected Goaded static mode, got {static_abilities:?}"
            );
        }
        other => panic!("expected GenericEffect goad sub, got {other:?}"),
    }
}

/// CR 701.15a + CR 701.15b + CR 603.2 (issue #9607): end to end, a Faerie's
/// combat damage makes the damaged player create the Pirate, and that token is
/// goaded permanently by Nettling Nuisance's controller — not by the token's
/// own controller — so it must attack a player other than P0 if able.
#[test]
fn nettling_nuisance_runtime_token_goaded_by_trigger_controller() {
    use engine::game::combat::AttackTarget;
    use engine::game::scenario::{GameScenario, P0, P1};
    use engine::types::actions::GameAction;
    use engine::types::game_state::WaitingFor;
    use engine::types::phase::Phase;

    let mut scenario = GameScenario::new();
    scenario.at_phase(Phase::PreCombatMain);
    let nuisance = scenario
        .add_creature_from_oracle(P0, "Nettling Nuisance", 2, 2, NETTLING_NUISANCE)
        .with_subtypes(vec!["Faerie"])
        .id();
    let mut runner = scenario.build();
    runner.advance_to_combat();
    runner
        .declare_attackers(&[(nuisance, AttackTarget::Player(P1))])
        .expect("declare attacker");
    let _ = runner.combat_damage();
    for _ in 0..16 {
        if runner.state().stack.is_empty() {
            break;
        }
        if !matches!(runner.state().waiting_for, WaitingFor::Priority { .. }) {
            break;
        }
        runner
            .act(GameAction::PassPriority)
            .expect("resolve trigger");
    }
    let state = runner.state();
    assert!(
        state.stack.is_empty(),
        "trigger must resolve: {:?}",
        state.stack
    );

    let pirates: Vec<_> = state
        .battlefield
        .iter()
        .filter(|id| {
            state
                .objects
                .get(id)
                .is_some_and(|o| o.is_token && o.card_types.subtypes.iter().any(|s| s == "Pirate"))
        })
        .copied()
        .collect();
    assert_eq!(pirates.len(), 1, "exactly one Pirate token");
    let token = pirates[0];
    assert_eq!(
        state.objects[&token].controller, P1,
        "the damaged player creates and controls the token"
    );
    assert!(
        state.transient_continuous_effects.iter().any(|effect| {
            effect.controller == P0
                && effect.duration == Duration::Permanent
                && effect.affected == TargetFilter::SpecificObject { id: token }
                && effect.modifications.iter().any(|m| {
                    matches!(
                        m,
                        ContinuousModification::AddStaticMode {
                            mode: StaticMode::Goaded
                        }
                    )
                })
        }),
        "the Pirate must be goaded for the rest of the game by P0: {:?}",
        state.transient_continuous_effects
    );
}
