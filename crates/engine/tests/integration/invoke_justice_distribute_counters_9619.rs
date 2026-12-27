//! CR 608.2c + CR 608.2d + CR 115.10a (#9619): resolution-time counter
//! distributions — Invoke Justice, Blessing of Frost, Crashing Wave, and
//! bounded-recipient counter distributions.

use engine::ai_support::candidate_actions;
use engine::game::object_reads::Reader;
use engine::game::scenario::{GameRunner, GameScenario, P0, P1};
use engine::types::ability::TargetRef;
use engine::types::actions::GameAction;
use engine::types::counter::CounterType;
use engine::types::game_state::{CastPaymentMode, DistributionScope, DistributionUnit, WaitingFor};
use engine::types::identifiers::ObjectId;
use engine::types::keywords::Keyword;
use engine::types::mana::{ManaColor, ManaCost, ManaCostShard};
use engine::types::phase::Phase;
use engine::types::zones::Zone;

const INVOKE_JUSTICE_ORACLE: &str = "Return target permanent card from your graveyard to the battlefield, then distribute four +1/+1 counters among any number of creatures and/or Vehicles target player controls.";

const BLESSING_OF_FROST_ORACLE: &str = "Distribute X +1/+1 counters among any number of creatures you control, where X is the amount of {S} spent to cast this spell. Then draw a card for each creature you control with power 4 or greater.";

const CRASHING_WAVE_ORACLE: &str = "Tap up to X target creatures, then distribute three stun counters among any number of tapped creatures your opponents control.";

fn counters(runner: &GameRunner, id: ObjectId, kind: CounterType) -> u32 {
    runner.state().objects[&id]
        .counters(Reader::Outside)
        .get(&kind)
        .copied()
        .unwrap_or(0)
}

fn cast_spell(runner: &GameRunner, spell: ObjectId) -> GameAction {
    GameAction::CastSpell {
        object_id: spell,
        card_id: runner.state().objects[&spell].card_id,
        targets: vec![],
        payment_mode: CastPaymentMode::Auto,
    }
}

fn pass_until_wait_or_empty(runner: &mut GameRunner) -> Option<WaitingFor> {
    for _ in 0..16 {
        match &runner.state().waiting_for {
            WaitingFor::Priority { .. } if runner.state().stack.is_empty() => return None,
            WaitingFor::Priority { .. } => {
                runner.act(GameAction::PassPriority).expect("pass priority");
            }
            WaitingFor::DistributeAmong { .. } => return Some(runner.state().waiting_for.clone()),
            other => panic!("unexpected wait while resolving spell: {other:?}"),
        }
    }
    panic!("spell never finished resolving");
}

#[test]
fn invoke_justice_returns_creature_and_distributes_counters_at_resolution() {
    let mut s = GameScenario::new();
    s.at_phase(Phase::PreCombatMain);

    // 5 Plains for {1}{W}{W}{W}{W}
    for _ in 0..5 {
        s.add_basic_land(P0, ManaColor::White);
    }

    let returned = s.add_creature_to_graveyard(P0, "Returned Bear", 2, 2).id();
    let shroud_bear = s
        .add_creature(P0, "Shroud Bear", 2, 2)
        .with_keyword(Keyword::Shroud)
        .id();
    let opp_bear = s.add_creature(P1, "Opp Bear", 2, 2).id();

    let spell = s
        .add_spell_to_hand_from_oracle(P0, "Invoke Justice", false, INVOKE_JUSTICE_ORACLE)
        .with_mana_cost(ManaCost::Cost {
            shards: vec![
                ManaCostShard::White,
                ManaCostShard::White,
                ManaCostShard::White,
                ManaCostShard::White,
            ],
            generic: 1,
        })
        .id();

    let mut runner = s.build();

    // Cast Invoke Justice: chooses permanent card in graveyard AND target player at cast time.
    let cast = cast_spell(&runner, spell);
    runner.act(cast).expect("start casting Invoke Justice");

    runner
        .act(GameAction::ChooseTarget {
            target: Some(TargetRef::Object(returned)),
        })
        .expect("choose graveyard permanent target");

    runner
        .act(GameAction::ChooseTarget {
            target: Some(TargetRef::Player(P0)),
        })
        .expect("choose target player");

    // CR 608.2d: counters must NOT be distributed at cast time; spell is on the stack.
    assert!(
        matches!(runner.state().waiting_for, WaitingFor::Priority { .. }),
        "expected Priority after casting Invoke Justice (no cast-time distribution), got {:?}",
        runner.state().waiting_for
    );
    assert_eq!(runner.state().stack.len(), 1);

    // Resolve Invoke Justice: Returned Bear enters battlefield, then resolution pauses for
    // counter distribution among P0's creatures/Vehicles (including Returned Bear & Shroud Bear).
    let wait = pass_until_wait_or_empty(&mut runner);
    let Some(WaitingFor::DistributeAmong {
        player,
        total,
        targets,
        unit,
        scope,
    }) = wait
    else {
        panic!("expected resolution-time DistributeAmong, got {wait:?}");
    };
    assert_eq!(player, P0);
    assert_eq!(total, 4);
    assert_eq!(unit, DistributionUnit::Counters("P1P1".to_string()));
    assert!(matches!(
        scope,
        DistributionScope::ResolutionCandidates { .. }
    ));
    assert_eq!(runner.state().objects[&returned].zone, Zone::Battlefield);
    assert!(
        targets.contains(&TargetRef::Object(returned)),
        "returned creature must be eligible for counters: {targets:?}"
    );
    assert!(
        targets.contains(&TargetRef::Object(shroud_bear)),
        "untargeted choice must ignore shroud (CR 115.10a): {targets:?}"
    );
    assert!(
        !targets.contains(&TargetRef::Object(opp_bear)),
        "opponent's creature must not be eligible when P0 was targeted: {targets:?}"
    );

    // AI candidate actions must produce legal counter distributions without panicking.
    let ai_actions = candidate_actions(runner.state());
    assert!(
        !ai_actions.is_empty()
            && ai_actions
                .iter()
                .all(|c| matches!(c.action, GameAction::DistributeAmong { .. })),
        "expected legal DistributeAmong AI candidates, got {ai_actions:?}"
    );

    // Distribute 3 counters to Returned Bear and 1 counter to Shroud Bear.
    runner
        .act(GameAction::DistributeAmong {
            distribution: vec![
                (TargetRef::Object(returned), 3),
                (TargetRef::Object(shroud_bear), 1),
            ],
        })
        .expect("apply resolution-time counter distribution");

    assert_eq!(counters(&runner, returned, CounterType::Plus1Plus1), 3);
    assert_eq!(counters(&runner, shroud_bear, CounterType::Plus1Plus1), 1);
    assert_eq!(counters(&runner, opp_bear, CounterType::Plus1Plus1), 0);
    assert!(runner.state().stack.is_empty());
    assert!(matches!(
        runner.state().waiting_for,
        WaitingFor::Priority { player: P0 }
    ));
}

#[test]
fn invoke_justice_single_candidate_auto_applies_and_zero_candidates_no_ops() {
    let invoke_cost = ManaCost::Cost {
        shards: vec![
            ManaCostShard::White,
            ManaCostShard::White,
            ManaCostShard::White,
            ManaCostShard::White,
        ],
        generic: 1,
    };

    // Subcase A: single eligible Vehicle on battlefield -> auto-applies all 4 counters.
    {
        let mut s = GameScenario::new();
        s.at_phase(Phase::PreCombatMain);
        for _ in 0..5 {
            s.add_basic_land(P0, ManaColor::White);
        }
        let returned_land = s.add_land_to_graveyard(P0, "Returned Plains").id();
        let vehicle = s
            .add_artifact_from_oracle(P0, "Test Vehicle", "")
            .with_subtypes(vec!["Vehicle"])
            .id();
        let spell = s
            .add_spell_to_hand_from_oracle(P0, "Invoke Justice", false, INVOKE_JUSTICE_ORACLE)
            .with_mana_cost(invoke_cost.clone())
            .id();

        let mut runner = s.build();
        let cast = cast_spell(&runner, spell);
        runner.act(cast).unwrap();
        runner
            .act(GameAction::ChooseTarget {
                target: Some(TargetRef::Object(returned_land)),
            })
            .unwrap();
        runner
            .act(GameAction::ChooseTarget {
                target: Some(TargetRef::Player(P0)),
            })
            .unwrap();

        let wait = pass_until_wait_or_empty(&mut runner);
        assert!(
            wait.is_none(),
            "single candidate should auto-apply without prompting, got {wait:?}"
        );
        assert_eq!(
            runner.state().objects[&returned_land].zone,
            Zone::Battlefield
        );
        assert_eq!(counters(&runner, vehicle, CounterType::Plus1Plus1), 4);
    }

    // Subcase B: target opponent controls 0 creatures/Vehicles -> no-ops cleanly.
    {
        let mut s = GameScenario::new();
        s.at_phase(Phase::PreCombatMain);
        for _ in 0..5 {
            s.add_basic_land(P0, ManaColor::White);
        }
        let returned_land = s.add_land_to_graveyard(P0, "Returned Plains").id();
        let spell = s
            .add_spell_to_hand_from_oracle(P0, "Invoke Justice", false, INVOKE_JUSTICE_ORACLE)
            .with_mana_cost(invoke_cost)
            .id();

        let mut runner = s.build();
        let cast = cast_spell(&runner, spell);
        runner.act(cast).unwrap();
        runner
            .act(GameAction::ChooseTarget {
                target: Some(TargetRef::Object(returned_land)),
            })
            .unwrap();
        runner
            .act(GameAction::ChooseTarget {
                target: Some(TargetRef::Player(P1)),
            })
            .unwrap();

        let wait = pass_until_wait_or_empty(&mut runner);
        assert!(
            wait.is_none(),
            "zero candidates should no-op cleanly, got {wait:?}"
        );
        assert_eq!(
            runner.state().objects[&returned_land].zone,
            Zone::Battlefield
        );
    }
}

#[test]
fn blessing_of_frost_distributes_counters_at_resolution_then_draws_tail() {
    let mut s = GameScenario::new();
    s.at_phase(Phase::PreCombatMain);

    // 4 Snow-Covered Forests -> X = 4 snow mana spent.
    for i in 0..4 {
        s.add_land(P0, &format!("Snow-Covered Forest {i}"))
            .as_snow()
            .with_subtypes(vec!["Forest"]);
    }
    for i in 0..5 {
        s.add_creature_to_library_top(P0, &format!("Lib Bear {i}"), 2, 2);
    }

    let c1 = s.add_creature(P0, "Bear A", 2, 2).id();
    let c2 = s.add_creature(P0, "Bear B", 2, 2).id();

    let spell = s
        .add_spell_to_hand_from_oracle(P0, "Blessing of Frost", false, BLESSING_OF_FROST_ORACLE)
        .with_mana_cost(ManaCost::Cost {
            shards: vec![ManaCostShard::Green],
            generic: 3,
        })
        .id();

    let mut runner = s.build();
    let hand_before = runner.state().players[P0.0 as usize].hand.len();

    let cast = cast_spell(&runner, spell);
    runner
        .act(cast)
        .expect("cast Blessing of Frost with no cast-time target or distribution");

    assert!(
        matches!(runner.state().waiting_for, WaitingFor::Priority { .. }),
        "Blessing of Frost must not prompt for cast-time distribution, got {:?}",
        runner.state().waiting_for
    );

    let wait = pass_until_wait_or_empty(&mut runner);
    let Some(WaitingFor::DistributeAmong {
        player,
        total,
        targets,
        unit,
        scope,
    }) = wait
    else {
        panic!("expected resolution-time DistributeAmong for Blessing of Frost, got {wait:?}");
    };
    assert_eq!(player, P0);
    assert_eq!(total, 4);
    assert_eq!(unit, DistributionUnit::Counters("P1P1".to_string()));
    assert!(matches!(
        scope,
        DistributionScope::ResolutionCandidates { .. }
    ));
    assert_eq!(targets.len(), 2);

    // Put 2 +1/+1 counters on each bear so both become 4/4 -> tail draws 2 cards.
    runner
        .act(GameAction::DistributeAmong {
            distribution: vec![(TargetRef::Object(c1), 2), (TargetRef::Object(c2), 2)],
        })
        .expect("distribute counters for Blessing of Frost");

    assert_eq!(counters(&runner, c1, CounterType::Plus1Plus1), 2);
    assert_eq!(counters(&runner, c2, CounterType::Plus1Plus1), 2);
    // Cast spent 1 card from hand, then drew 2 cards -> net +1.
    let hand_after = runner.state().players[P0.0 as usize].hand.len();
    assert_eq!(
        hand_after,
        hand_before - 1 + 2,
        "continuation tail must draw a card for each creature with power >= 4"
    );
}

#[test]
fn crashing_wave_ignores_inherited_targets_and_distributes_stun_counters_at_resolution() {
    let mut s = GameScenario::new();
    s.at_phase(Phase::PreCombatMain);

    for _ in 0..3 {
        s.add_basic_land(P0, ManaColor::Blue);
    }

    let p0_tapped = s.add_creature(P0, "Own Tapped Bear", 2, 2).id();
    let opp_untapped_target = s.add_creature(P1, "Opp Untapped Target", 2, 2).id();
    let opp_already_tapped = s.add_creature(P1, "Opp Already Tapped", 2, 2).id();
    let opp_stays_untapped = s.add_creature(P1, "Opp Untapped Other", 2, 2).id();

    let spell = s
        .add_spell_to_hand_from_oracle(P0, "Crashing Wave", false, CRASHING_WAVE_ORACLE)
        .with_mana_cost(ManaCost::Cost {
            shards: vec![ManaCostShard::X, ManaCostShard::Blue],
            generic: 0,
        })
        .id();

    let mut runner = s.build();
    runner
        .state_mut()
        .objects
        .get_mut(&p0_tapped)
        .unwrap()
        .tapped = true;
    runner
        .state_mut()
        .objects
        .get_mut(&opp_already_tapped)
        .unwrap()
        .tapped = true;

    let cast = cast_spell(&runner, spell);
    runner.act(cast).expect("start casting Crashing Wave");

    runner
        .act(GameAction::ChooseX { value: 1 })
        .expect("choose X = 1");

    runner
        .act(GameAction::ChooseTarget {
            target: Some(TargetRef::Object(opp_untapped_target)),
        })
        .expect("choose tap target");

    // No cast-time distribution.
    assert!(matches!(
        runner.state().waiting_for,
        WaitingFor::Priority { .. }
    ));

    let wait = pass_until_wait_or_empty(&mut runner);
    let Some(WaitingFor::DistributeAmong {
        player,
        total,
        targets,
        unit,
        scope,
    }) = wait
    else {
        panic!("expected resolution-time DistributeAmong for Crashing Wave, got {wait:?}");
    };
    assert_eq!(player, P0);
    assert_eq!(total, 3);
    assert_eq!(unit, DistributionUnit::Counters("stun".to_string()));
    assert!(matches!(
        scope,
        DistributionScope::ResolutionCandidates { .. }
    ));
    assert!(
        targets.contains(&TargetRef::Object(opp_untapped_target)),
        "creature tapped by clause 1 must be a stun counter candidate: {targets:?}"
    );
    assert!(
        targets.contains(&TargetRef::Object(opp_already_tapped)),
        "already-tapped opponent creature must be a candidate (inherited targets must not hide it): {targets:?}"
    );
    assert!(!targets.contains(&TargetRef::Object(opp_stays_untapped)));
    assert!(!targets.contains(&TargetRef::Object(p0_tapped)));

    runner
        .act(GameAction::DistributeAmong {
            distribution: vec![
                (TargetRef::Object(opp_untapped_target), 2),
                (TargetRef::Object(opp_already_tapped), 1),
            ],
        })
        .expect("distribute stun counters");

    assert_eq!(counters(&runner, opp_untapped_target, CounterType::Stun), 2);
    assert_eq!(counters(&runner, opp_already_tapped, CounterType::Stun), 1);
}

#[test]
fn bounded_resolution_counter_distribution_enforces_max_recipients() {
    let mut s = GameScenario::new();
    s.at_phase(Phase::PreCombatMain);

    let c1 = s.add_creature(P0, "Bear 1", 2, 2).id();
    let c2 = s.add_creature(P0, "Bear 2", 2, 2).id();
    let c3 = s.add_creature(P0, "Bear 3", 2, 2).id();

    let spell = s
        .add_spell_to_hand_from_oracle(
            P0,
            "Bounded Distribute",
            false,
            "Distribute three +1/+1 counters among one or two creatures you control.",
        )
        .with_mana_cost(ManaCost::zero())
        .id();

    let mut runner = s.build();
    let cast = cast_spell(&runner, spell);
    runner.act(cast).expect("cast bounded distribute spell");

    let wait = pass_until_wait_or_empty(&mut runner);
    assert!(matches!(
        wait,
        Some(WaitingFor::DistributeAmong {
            total: 3,
            scope: DistributionScope::ResolutionCandidates { .. },
            ..
        })
    ));

    // Distributing among 3 creatures exceeds the printed "one or two" cap.
    assert!(
        runner
            .act(GameAction::DistributeAmong {
                distribution: vec![
                    (TargetRef::Object(c1), 1),
                    (TargetRef::Object(c2), 1),
                    (TargetRef::Object(c3), 1),
                ],
            })
            .is_err(),
        "must reject distribution exceeding max_recipients = 2"
    );

    // Zero-amount entries are rejected and cannot bypass or count toward max_recipients.
    assert!(
        runner
            .act(GameAction::DistributeAmong {
                distribution: vec![
                    (TargetRef::Object(c1), 2),
                    (TargetRef::Object(c2), 1),
                    (TargetRef::Object(c3), 0),
                ],
            })
            .is_err(),
        "must reject zero-amount entries"
    );

    // Distributing among 2 creatures is legal.
    runner
        .act(GameAction::DistributeAmong {
            distribution: vec![(TargetRef::Object(c1), 2), (TargetRef::Object(c2), 1)],
        })
        .expect("accept distribution within max_recipients = 2");

    assert_eq!(counters(&runner, c1, CounterType::Plus1Plus1), 2);
    assert_eq!(counters(&runner, c2, CounterType::Plus1Plus1), 1);
    assert_eq!(counters(&runner, c3, CounterType::Plus1Plus1), 0);
}
