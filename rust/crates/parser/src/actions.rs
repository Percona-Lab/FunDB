// Made by rust/reference/parser/gen from TiDB's parser (Apache-2.0). Do not change by hand.

#![allow(
    clippy::all,
    unused_mut,
    unused_variables,
    unused_assignments,
    unused_parens,
    unused_braces,
    unused_imports,
    unreachable_code
)]

use crate::base::*;
use crate::help::*;
use crate::lexer::is_in_token_map;
use crate::make::*;
use crate::parse::*;
use crate::types::*;
use crate::vals::Val;
use crate::*;

/// Functions that run an action and put its value on the stack.
macro_rules! actions {
    ($($f:ident,)*) => {
        [$(|p, b| {
            let v = $f(p, b)?;
            p.put(b, v);
            Ok(())
        },)*]
    };
}

/// `AlterTableStmt: alter IgnoreOptional tableKwd TableName AlterTableSpecListOpt AlterTableSpecSingleOpt`
#[inline(always)]
fn r2<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut specs = p.get::<Vec<AlterTableSpec>>(b + 4)?;
    if !p.is_nil(b + 5) {
        let mut spec = p.get::<P<AlterTableSpec>>(b + 5)?;
        if spec.tp == AlterTableType::AffinityPolicy
            || spec.tp == AlterTableType::PartitionAffinityPolicy
        {
            if specs.len() > 1
                || (specs.len() == 1 && nn!(item(&specs, 0)).tp != AlterTableType::Algorithm)
            {
                let e = p.errorf("AFFINITY_POLICY must be the only ALTER TABLE action", &[]);
                p.append_error(e);
                return Err(Abort);
            }
            spec.no_backslash_escapes = p.sql_mode().has_no_backslash_escapes_mode();
        }
        specs.push(spec.into_inner());
    }
    Ok(Val::Stmt(Stmt::from(P::new(AlterTableStmt {
        table: p.get::<P<TableName>>(b + 3)?,
        specs: specs,
        text: Text::default(),
    }))))
}

/// `AlterTableStmt: alter IgnoreOptional tableKwd TableName analyze partition PartitionNameList AnalyzeOptionListOpt`
#[inline(always)]
fn r3<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(AnalyzeTableStmt {
        table_names: vec![p.get::<P<TableName>>(b + 3)?.into_inner()],
        partition_names: p.get::<Vec<CiStr>>(b + 6)?,
        analyze_opts: p.get::<Vec<AnalyzeOpt>>(b + 7)?,
        ..Default::default()
    }))))
}

/// `AlterTableStmt: alter IgnoreOptional tableKwd TableName analyze partition PartitionNameList index IndexNameList AnalyzeOptionListOpt`
#[inline(always)]
fn r4<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(AnalyzeTableStmt {
        table_names: vec![p.get::<P<TableName>>(b + 3)?.into_inner()],
        partition_names: p.get::<Vec<CiStr>>(b + 6)?,
        index_names: p.get::<Vec<CiStr>>(b + 8)?,
        index_flag: true,
        analyze_opts: p.get::<Vec<AnalyzeOpt>>(b + 9)?,
        ..Default::default()
    }))))
}

/// `AlterTableStmt: alter IgnoreOptional tableKwd TableName compact`
#[inline(always)]
fn r5<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(CompactTableStmt {
        table: p.get::<P<TableName>>(b + 3)?,
        replica_kind: CompactReplicaKind::All,
        partition_names: Default::default(),
        text: Text::default(),
    }))))
}

/// `AlterTableStmt: alter IgnoreOptional tableKwd TableName compact tiFlash replica`
#[inline(always)]
fn r6<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(CompactTableStmt {
        table: p.get::<P<TableName>>(b + 3)?,
        replica_kind: CompactReplicaKind::TiFlash,
        partition_names: Default::default(),
        text: Text::default(),
    }))))
}

/// `AlterTableStmt: alter IgnoreOptional tableKwd TableName compact partition PartitionNameList`
#[inline(always)]
fn r7<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(CompactTableStmt {
        table: p.get::<P<TableName>>(b + 3)?,
        partition_names: p.get::<Vec<CiStr>>(b + 6)?,
        replica_kind: CompactReplicaKind::All,
        text: Text::default(),
    }))))
}

/// `AlterTableStmt: alter IgnoreOptional tableKwd TableName compact partition PartitionNameList tiFlash replica`
#[inline(always)]
fn r8<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(CompactTableStmt {
        table: p.get::<P<TableName>>(b + 3)?,
        partition_names: p.get::<Vec<CiStr>>(b + 6)?,
        replica_kind: CompactReplicaKind::TiFlash,
        text: Text::default(),
    }))))
}

/// `SplitIndexListOpt: `
#[inline(always)]
fn r9<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::None)
}

/// `SplitIndexListOpt: SplitIndexList`
#[inline(always)]
fn r10<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::SplitIndexOptionList(
        p.get::<Vec<SplitIndexOption>>(b)?,
    ))
}

/// `SplitIndexList: SplitIndexOption`
#[inline(always)]
fn r11<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::SplitIndexOptionList(vec![
        p.get::<P<SplitIndexOption>>(b)?.into_inner(),
    ]))
}

/// `SplitIndexList: SplitIndexList SplitIndexOption`
#[inline(always)]
fn r12<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::SplitIndexOptionList(pushed(
        p.get::<Vec<SplitIndexOption>>(b)?,
        p.get::<P<SplitIndexOption>>(b + 1)?.into_inner(),
    )))
}

/// `SplitIndexOption: split primary key SplitOptionBetween`
#[inline(always)]
fn r13<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::SplitIndexOption(P::new(SplitIndexOption {
        primary_key: true,
        index_name: CiStr::from_static("PRIMARY"),
        split_opt: p.get::<P<SplitOption>>(b + 3)?,
        table_level: Default::default(),
    })))
}

/// `SplitIndexOption: split index Identifier SplitOptionBetween`
#[inline(always)]
fn r14<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::SplitIndexOption(P::new(SplitIndexOption {
        index_name: p.ci(b + 2)?,
        split_opt: p.get::<P<SplitOption>>(b + 3)?,
        table_level: Default::default(),
        primary_key: Default::default(),
    })))
}

/// `SplitIndexOption: split SplitOptionBetween`
#[inline(always)]
fn r15<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::SplitIndexOption(P::new(SplitIndexOption {
        table_level: true,
        split_opt: p.get::<P<SplitOption>>(b + 1)?,
        primary_key: Default::default(),
        index_name: Default::default(),
    })))
}

/// `ResourceGroupOptionList: DirectResourceGroupOption`
#[inline(always)]
fn r16<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::ResourceGroupOptionList(vec![
        p.get::<P<ResourceGroupOption>>(b)?.into_inner(),
    ]))
}

/// `ResourceGroupOptionList: ResourceGroupOptionList DirectResourceGroupOption`
#[inline(always)]
fn r17<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    add_option::<ResourceGroupOption>(
        p,
        b,
        b + 1,
        |a, n| a.tp == n.tp,
        "Dupliated options specified",
    )
}

/// `ResourceGroupOptionList: ResourceGroupOptionList ',' DirectResourceGroupOption`
#[inline(always)]
fn r18<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    add_option::<ResourceGroupOption>(
        p,
        b,
        b + 2,
        |a, n| a.tp == n.tp,
        "Dupliated options specified",
    )
}

/// `ResourceGroupPriorityOption: low`
#[inline(always)]
fn r19<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Uint64(1))
}

/// `ResourceGroupPriorityOption: medium`
#[inline(always)]
fn r20<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Uint64(8))
}

/// `ResourceGroupPriorityOption: high`
#[inline(always)]
fn r21<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Uint64(16))
}

/// `ResourceGroupRunawayOptionList: DirectResourceGroupRunawayOption`
#[inline(always)]
fn r22<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::ResourceGroupRunawayOptionList(vec![
        p.get::<P<ResourceGroupRunawayOption>>(b)?.into_inner(),
    ]))
}

/// `ResourceGroupRunawayOptionList: ResourceGroupRunawayOptionList DirectResourceGroupRunawayOption`
#[inline(always)]
fn r23<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    // There can be several rules.
    add_option::<ResourceGroupRunawayOption>(
        p,
        b,
        b + 1,
        |a, n| a.tp == n.tp && a.tp != RunawayOptionType::Rule,
        "Dupliated runaway options specified",
    )
}

/// `ResourceGroupRunawayOptionList: ResourceGroupRunawayOptionList ',' DirectResourceGroupRunawayOption`
#[inline(always)]
fn r24<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    add_option::<ResourceGroupRunawayOption>(
        p,
        b,
        b + 2,
        |a, n| a.tp == n.tp && a.tp != RunawayOptionType::Rule,
        "Dupliated runaway options specified",
    )
}

/// `ResourceGroupRunawayWatchOption: exact`
#[inline(always)]
fn r25<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::RunawayWatchType(RunawayWatchType::Exact))
}

/// `ResourceGroupRunawayWatchOption: similar`
#[inline(always)]
fn r26<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::RunawayWatchType(RunawayWatchType::Similar))
}

/// `ResourceGroupRunawayWatchOption: plan`
#[inline(always)]
fn r27<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::RunawayWatchType(RunawayWatchType::Plan))
}

/// `ResourceGroupRunawayActionOption: dryRun`
#[inline(always)]
fn r28<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::ResourceGroupRunawayActionOption(P::new(
        ResourceGroupRunawayActionOption {
            type_: RunawayActionType::DryRun,
            ..Default::default()
        },
    )))
}

/// `ResourceGroupRunawayActionOption: cooldown`
#[inline(always)]
fn r29<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::ResourceGroupRunawayActionOption(P::new(
        ResourceGroupRunawayActionOption {
            type_: RunawayActionType::Cooldown,
            ..Default::default()
        },
    )))
}

/// `ResourceGroupRunawayActionOption: kill`
#[inline(always)]
fn r30<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::ResourceGroupRunawayActionOption(P::new(
        ResourceGroupRunawayActionOption {
            type_: RunawayActionType::Kill,
            ..Default::default()
        },
    )))
}

/// `ResourceGroupRunawayActionOption: switchGroup '(' ResourceGroupName ')'`
#[inline(always)]
fn r31<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::ResourceGroupRunawayActionOption(P::new(
        ResourceGroupRunawayActionOption {
            type_: RunawayActionType::SwitchGroup,
            switch_group_name: p.ci(b + 2)?,
        },
    )))
}

/// `DirectResourceGroupRunawayOption: execElapsed EqOpt stringLit`
#[inline(always)]
fn r32<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let _ = match parse_go_duration(p.ident_ref(b + 2)?) {
        Ok(v) => v,
        Err(err) => {
            let e = p.errorf(
                "The EXEC_ELAPSED option is not a valid duration: %s",
                &[Arg::S(bytes(&err.full()))],
            );
            p.append_error(e);
            return Err(Abort);
        }
    };
    Ok(Val::ResourceGroupRunawayOption(P::new(
        ResourceGroupRunawayOption {
            tp: RunawayOptionType::Rule,
            rule_option: Some(P::new(ResourceGroupRunawayRuleOption {
                tp: RunawayRuleOptionType::ExecElapsed,
                exec_elapsed: p.ident(b + 2)?,
                ..Default::default()
            })),
            ..Default::default()
        },
    )))
}

/// `DirectResourceGroupRunawayOption: processedKeys EqOpt intLit`
#[inline(always)]
fn r33<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::ResourceGroupRunawayOption(P::new(
        ResourceGroupRunawayOption {
            tp: RunawayOptionType::Rule,
            rule_option: Some(P::new(ResourceGroupRunawayRuleOption {
                tp: RunawayRuleOptionType::ProcessedKeys,
                processed_keys: *p.peek::<i64>(b + 2)?,
                ..Default::default()
            })),
            ..Default::default()
        },
    )))
}

/// `DirectResourceGroupRunawayOption: ru EqOpt intLit`
#[inline(always)]
fn r34<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::ResourceGroupRunawayOption(P::new(
        ResourceGroupRunawayOption {
            tp: RunawayOptionType::Rule,
            rule_option: Some(P::new(ResourceGroupRunawayRuleOption {
                tp: RunawayRuleOptionType::RequestUnit,
                request_unit: *p.peek::<i64>(b + 2)?,
                ..Default::default()
            })),
            ..Default::default()
        },
    )))
}

/// `DirectResourceGroupRunawayOption: action EqOpt ResourceGroupRunawayActionOption`
#[inline(always)]
fn r35<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::ResourceGroupRunawayOption(P::new(
        ResourceGroupRunawayOption {
            tp: RunawayOptionType::Action,
            action_option: Some(p.get::<P<ResourceGroupRunawayActionOption>>(b + 2)?),
            ..Default::default()
        },
    )))
}

/// `DirectResourceGroupRunawayOption: watch EqOpt ResourceGroupRunawayWatchOption WatchDurationOption`
#[inline(always)]
fn r36<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut dur = to_lower(p.peek::<Str>(b + 3)?);
    if same(&dur, "unlimited") {
        dur = Str::new();
    }
    if dur.len() > 0 {
        let _ = match parse_go_duration(&dur) {
            Ok(v) => v,
            Err(err) => {
                let e = p.errorf(
                    "The WATCH DURATION option is not a valid duration: %s",
                    &[Arg::S(bytes(&err.full()))],
                );
                p.append_error(e);
                return Err(Abort);
            }
        };
    }
    Ok(Val::ResourceGroupRunawayOption(P::new(
        ResourceGroupRunawayOption {
            tp: RunawayOptionType::Watch,
            watch_option: Some(P::new(ResourceGroupRunawayWatchOption {
                type_: *p.peek::<RunawayWatchType>(b + 2)?,
                duration: dur,
            })),
            ..Default::default()
        },
    )))
}

/// `WatchDurationOption: `
#[inline(always)]
fn r37<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Str(Str::new()))
}

/// `WatchDurationOption: timeDuration EqOpt stringLit`
#[inline(always)]
fn r38<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Str(p.ident(b + 2)?))
}

/// `DirectResourceGroupOption: ruRate EqOpt LengthNum`
#[inline(always)]
fn r40<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::ResourceGroupOption(P::new(ResourceGroupOption {
        tp: ResourceUnitType::RURate,
        uint_value: *p.peek::<u64>(b + 2)?,
        ..Default::default()
    })))
}

/// `DirectResourceGroupOption: ruRate EqOpt unlimited`
#[inline(always)]
fn r41<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::ResourceGroupOption(P::new(ResourceGroupOption {
        tp: ResourceUnitType::RURate,
        burstable: BurstableType::Unlimited,
        ..Default::default()
    })))
}

/// `DirectResourceGroupOption: priority EqOpt ResourceGroupPriorityOption`
#[inline(always)]
fn r42<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::ResourceGroupOption(P::new(ResourceGroupOption {
        tp: ResourceUnitType::Priority,
        uint_value: *p.peek::<u64>(b + 2)?,
        ..Default::default()
    })))
}

/// `DirectResourceGroupOption: burstable`
#[inline(always)]
fn r43<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::ResourceGroupOption(P::new(ResourceGroupOption {
        tp: ResourceUnitType::Burstable,
        burstable: BurstableType::Moderated,
        ..Default::default()
    })))
}

/// `DirectResourceGroupOption: burstable EqOpt unlimited`
#[inline(always)]
fn r45<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::ResourceGroupOption(P::new(ResourceGroupOption {
        tp: ResourceUnitType::Burstable,
        burstable: BurstableType::Unlimited,
        ..Default::default()
    })))
}

/// `DirectResourceGroupOption: burstable EqOpt off`
#[inline(always)]
fn r46<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::ResourceGroupOption(P::new(ResourceGroupOption {
        tp: ResourceUnitType::Burstable,
        burstable: BurstableType::Disable,
        ..Default::default()
    })))
}

/// `DirectResourceGroupOption: queryLimit EqOpt '(' ResourceGroupRunawayOptionList ')'`
#[inline(always)]
fn r47<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::ResourceGroupOption(P::new(ResourceGroupOption {
        tp: ResourceUnitType::GroupRunaway,
        runaway_option_list: p.get::<Vec<ResourceGroupRunawayOption>>(b + 3)?,
        ..Default::default()
    })))
}

/// `DirectResourceGroupOption: queryLimit EqOpt '(' ')'`
#[inline(always)]
fn r48<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::ResourceGroupOption(P::new(ResourceGroupOption {
        tp: ResourceUnitType::GroupRunaway,
        runaway_option_list: Vec::new(),
        ..Default::default()
    })))
}

/// `DirectResourceGroupOption: background EqOpt '(' ResourceGroupBackgroundOptionList ')'`
#[inline(always)]
fn r50<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::ResourceGroupOption(P::new(ResourceGroupOption {
        tp: ResourceUnitType::GroupBackground,
        background_options: p.get::<Vec<ResourceGroupBackgroundOption>>(b + 3)?,
        ..Default::default()
    })))
}

/// `DirectResourceGroupOption: background EqOpt '(' ')'`
#[inline(always)]
fn r51<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::ResourceGroupOption(P::new(ResourceGroupOption {
        tp: ResourceUnitType::GroupBackground,
        background_options: Vec::new(),
        ..Default::default()
    })))
}

/// `ResourceGroupBackgroundOptionList: DirectResourceGroupBackgroundOption`
#[inline(always)]
fn r53<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::ResourceGroupBackgroundOptionList(vec![
        p.get::<P<ResourceGroupBackgroundOption>>(b)?.into_inner(),
    ]))
}

/// `ResourceGroupBackgroundOptionList: ResourceGroupBackgroundOptionList DirectResourceGroupBackgroundOption`
#[inline(always)]
fn r54<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    add_option::<ResourceGroupBackgroundOption>(
        p,
        b,
        b + 1,
        |a, n| a.type_ == n.type_,
        "Dupliated background options specified",
    )
}

/// `ResourceGroupBackgroundOptionList: ResourceGroupBackgroundOptionList ',' DirectResourceGroupBackgroundOption`
#[inline(always)]
fn r55<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    add_option::<ResourceGroupBackgroundOption>(
        p,
        b,
        b + 2,
        |a, n| a.type_ == n.type_,
        "Dupliated background options specified",
    )
}

/// `DirectResourceGroupBackgroundOption: taskTypes EqOpt stringLit`
#[inline(always)]
fn r56<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::ResourceGroupBackgroundOption(P::new(
        ResourceGroupBackgroundOption {
            type_: BackgroundOptionType::TaskNames,
            str_value: p.ident(b + 2)?,
            ..Default::default()
        },
    )))
}

/// `DirectResourceGroupBackgroundOption: utilizationLimit EqOpt LengthNum`
#[inline(always)]
fn r57<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::ResourceGroupBackgroundOption(P::new(
        ResourceGroupBackgroundOption {
            type_: BackgroundOptionType::UtilizationLimit,
            uint_value: *p.peek::<u64>(b + 2)?,
            ..Default::default()
        },
    )))
}

/// `PlacementOptionList: DirectPlacementOption`
#[inline(always)]
fn r58<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::PlacementOptionList(vec![
        p.get::<P<PlacementOption>>(b)?.into_inner(),
    ]))
}

/// `PlacementOptionList: PlacementOptionList DirectPlacementOption`
#[inline(always)]
fn r59<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::PlacementOptionList(pushed(
        p.get::<Vec<PlacementOption>>(b)?,
        p.get::<P<PlacementOption>>(b + 1)?.into_inner(),
    )))
}

/// `PlacementOptionList: PlacementOptionList ',' DirectPlacementOption`
#[inline(always)]
fn r60<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::PlacementOptionList(pushed(
        p.get::<Vec<PlacementOption>>(b)?,
        p.get::<P<PlacementOption>>(b + 2)?.into_inner(),
    )))
}

/// `DirectPlacementOption: primaryRegion EqOpt stringLit`
#[inline(always)]
fn r61<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::PlacementOption(P::new(PlacementOption {
        tp: PlacementOptionType::PrimaryRegion,
        str_value: p.ident(b + 2)?,
        ..Default::default()
    })))
}

/// `DirectPlacementOption: regions EqOpt stringLit`
#[inline(always)]
fn r62<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::PlacementOption(P::new(PlacementOption {
        tp: PlacementOptionType::Regions,
        str_value: p.ident(b + 2)?,
        ..Default::default()
    })))
}

/// `DirectPlacementOption: followers EqOpt LengthNum`
#[inline(always)]
fn r63<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut cnt = *p.peek::<u64>(b + 2)?;
    if cnt == 0 {
        let e = p.errorf("FOLLOWERS must be positive", &[]);
        p.append_error(e);
        return Err(Abort);
    }
    Ok(Val::PlacementOption(P::new(PlacementOption {
        tp: PlacementOptionType::FollowerCount,
        uint_value: cnt,
        ..Default::default()
    })))
}

/// `DirectPlacementOption: voters EqOpt LengthNum`
#[inline(always)]
fn r64<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::PlacementOption(P::new(PlacementOption {
        tp: PlacementOptionType::VoterCount,
        uint_value: *p.peek::<u64>(b + 2)?,
        ..Default::default()
    })))
}

/// `DirectPlacementOption: learners EqOpt LengthNum`
#[inline(always)]
fn r65<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::PlacementOption(P::new(PlacementOption {
        tp: PlacementOptionType::LearnerCount,
        uint_value: *p.peek::<u64>(b + 2)?,
        ..Default::default()
    })))
}

/// `DirectPlacementOption: schedule EqOpt stringLit`
#[inline(always)]
fn r66<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::PlacementOption(P::new(PlacementOption {
        tp: PlacementOptionType::Schedule,
        str_value: p.ident(b + 2)?,
        ..Default::default()
    })))
}

/// `DirectPlacementOption: constraints EqOpt stringLit`
#[inline(always)]
fn r67<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::PlacementOption(P::new(PlacementOption {
        tp: PlacementOptionType::Constraints,
        str_value: p.ident(b + 2)?,
        ..Default::default()
    })))
}

/// `DirectPlacementOption: leaderConstraints EqOpt stringLit`
#[inline(always)]
fn r68<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::PlacementOption(P::new(PlacementOption {
        tp: PlacementOptionType::LeaderConstraints,
        str_value: p.ident(b + 2)?,
        ..Default::default()
    })))
}

/// `DirectPlacementOption: followerConstraints EqOpt stringLit`
#[inline(always)]
fn r69<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::PlacementOption(P::new(PlacementOption {
        tp: PlacementOptionType::FollowerConstraints,
        str_value: p.ident(b + 2)?,
        ..Default::default()
    })))
}

/// `DirectPlacementOption: voterConstraints EqOpt stringLit`
#[inline(always)]
fn r70<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::PlacementOption(P::new(PlacementOption {
        tp: PlacementOptionType::VoterConstraints,
        str_value: p.ident(b + 2)?,
        ..Default::default()
    })))
}

/// `DirectPlacementOption: learnerConstraints EqOpt stringLit`
#[inline(always)]
fn r71<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::PlacementOption(P::new(PlacementOption {
        tp: PlacementOptionType::LearnerConstraints,
        str_value: p.ident(b + 2)?,
        ..Default::default()
    })))
}

/// `DirectPlacementOption: survivalPreferences EqOpt stringLit`
#[inline(always)]
fn r72<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::PlacementOption(P::new(PlacementOption {
        tp: PlacementOptionType::SurvivalPreferences,
        str_value: p.ident(b + 2)?,
        ..Default::default()
    })))
}

/// `PlacementPolicyOption: placement policy EqOpt stringLit`
#[inline(always)]
fn r73<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::PlacementOption(P::new(PlacementOption {
        tp: PlacementOptionType::Policy,
        str_value: p.ident(b + 3)?,
        ..Default::default()
    })))
}

/// `AttributesOpt: attributes EqOpt defaultKwd`
#[inline(always)]
fn r77<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::AttributesSpec(P::new(AttributesSpec {
        default: true,
        ..Default::default()
    })))
}

/// `AttributesOpt: attributes EqOpt stringLit`
#[inline(always)]
fn r78<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::AttributesSpec(P::new(AttributesSpec {
        default: false,
        attributes: p.ident(b + 2)?,
    })))
}

/// `StatsOptionsOpt: statsOptions EqOpt defaultKwd`
#[inline(always)]
fn r79<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::StatsOptionsSpec(P::new(StatsOptionsSpec {
        default: true,
        ..Default::default()
    })))
}

/// `StatsOptionsOpt: statsOptions EqOpt stringLit`
#[inline(always)]
fn r80<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::StatsOptionsSpec(P::new(StatsOptionsSpec {
        default: false,
        stats_options: p.ident(b + 2)?,
    })))
}

/// `AlterTableSpecSingleOpt: PartitionOpt`
#[inline(always)]
fn r81<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut yy = Val::None;
    if !p.is_nil(b) {
        yy = Val::AlterTableSpec(P::new(AlterTableSpec {
            tp: AlterTableType::Partition,
            partition: Some(p.get::<P<PartitionOptions>>(b)?),
            ..Default::default()
        }));
    } else {
        yy = Val::None;
    }
    Ok(yy)
}

/// `AlterTableSpecSingleOpt: remove partitioning`
#[inline(always)]
fn r82<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::AlterTableSpec(P::new(AlterTableSpec {
        tp: AlterTableType::RemovePartitioning,
        ..Default::default()
    })))
}

/// `AlterTableSpecSingleOpt: reorganize partition NoWriteToBinLogAliasOpt ReorganizePartitionRuleOpt`
#[inline(always)]
fn r83<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut ret = p.get::<P<AlterTableSpec>>(b + 3)?;
    ret.no_write_to_binlog = *p.peek::<bool>(b + 2)?;
    Ok(Val::AlterTableSpec(ret))
}

/// `AlterTableSpecSingleOpt: SplitIndexOption`
#[inline(always)]
fn r84<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::AlterTableSpec(P::new(AlterTableSpec {
        tp: AlterTableType::SplitIndex,
        split_index: Some(p.get::<P<SplitIndexOption>>(b)?),
        ..Default::default()
    })))
}

/// `AlterTableSpecSingleOpt: split maxValue partition less than '(' BitExpr ')'`
#[inline(always)]
fn r85<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut partition_method = PartitionMethod {
        expr: Some(p.get::<Expr>(b + 6)?),
        ..Default::default()
    };
    let mut start_offset = (p.begin as i64);
    let mut end_offset = (p.look as i64);
    Ok(Val::AlterTableSpec(P::new(AlterTableSpec {
        tp: AlterTableType::ReorganizeLastPartition,
        partition: Some(P::new(PartitionOptions {
            partition_method: partition_method,
            ..Default::default()
        })),
        ..Default::default()
    })))
}

/// `AlterTableSpecSingleOpt: merge first partition less than '(' BitExpr ')'`
#[inline(always)]
fn r86<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut partition_method = PartitionMethod {
        expr: Some(p.get::<Expr>(b + 6)?),
        ..Default::default()
    };
    let mut start_offset = (p.begin as i64);
    let mut end_offset = (p.look as i64);
    Ok(Val::AlterTableSpec(P::new(AlterTableSpec {
        tp: AlterTableType::ReorganizeFirstPartition,
        partition: Some(P::new(PartitionOptions {
            partition_method: partition_method,
            ..Default::default()
        })),
        ..Default::default()
    })))
}

/// `AlterTableSpecSingleOpt: partition Identifier AttributesOpt`
#[inline(always)]
fn r87<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::AlterTableSpec(P::new(AlterTableSpec {
        tp: AlterTableType::PartitionAttributes,
        partition_names: vec![p.ci(b + 1)?],
        attributes_spec: Some(p.get::<P<AttributesSpec>>(b + 2)?),
        ..Default::default()
    })))
}

/// `AlterTableSpecSingleOpt: AffinityPolicyLiteral`
#[inline(always)]
fn r88<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::AlterTableSpec(P::new(AlterTableSpec {
        tp: AlterTableType::AffinityPolicy,
        affinity_policy: p.ident(b)?,
        ..Default::default()
    })))
}

/// `AlterTableSpecSingleOpt: partition Identifier AffinityPolicyLiteral`
#[inline(always)]
fn r89<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::AlterTableSpec(P::new(AlterTableSpec {
        tp: AlterTableType::PartitionAffinityPolicy,
        partition_names: vec![p.ci(b + 1)?],
        affinity_policy: p.ident(b + 2)?,
        ..Default::default()
    })))
}

/// `AlterTableSpecSingleOpt: partition Identifier PartDefOptionList`
#[inline(always)]
fn r90<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::AlterTableSpec(P::new(AlterTableSpec {
        tp: AlterTableType::PartitionOptions,
        partition_names: vec![p.ci(b + 1)?],
        options: p.get::<Vec<TableOption>>(b + 2)?,
        ..Default::default()
    })))
}

/// `AlterTableSpecSingleOpt: remove ttl`
#[inline(always)]
fn r91<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::AlterTableSpec(P::new(AlterTableSpec {
        tp: AlterTableType::RemoveTTL,
        ..Default::default()
    })))
}

/// `LocationLabelList: `
#[inline(always)]
fn r92<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::StrList(Vec::new()))
}

/// `LocationLabelList: location labels StringList`
#[inline(always)]
fn r93<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(p.take(b + 2))
}

/// `AffinityPolicyLiteral: identifier EqOpt stringLit`
#[inline(always)]
fn r94<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut first = byte_at(&p.src, (p.begin as i64));
    if !(equal_fold(p.ident_ref(b)?, "AFFINITY_POLICY")) || first == b'`' || first == b'"' {
        let e = p.errorf("expected AFFINITY_POLICY", &[]);
        p.append_error(e);
        return Err(Abort);
    }
    Ok(p.take(b + 2))
}

/// `AlterTableSpec: TableOptionList`
#[inline(always)]
fn r95<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::AlterTableSpec(P::new(AlterTableSpec {
        tp: AlterTableType::Option,
        options: p.get::<Vec<TableOption>>(b)?,
        ..Default::default()
    })))
}

/// `AlterTableSpec: set tiFlash replica LengthNum LocationLabelList`
#[inline(always)]
fn r96<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut tiflash_replica_spec = P::new(TiFlashReplicaSpec {
        count: *p.peek::<u64>(b + 3)?,
        labels: p.get::<Vec<Str>>(b + 4)?,
        ..Default::default()
    });
    Ok(Val::AlterTableSpec(P::new(AlterTableSpec {
        tp: AlterTableType::SetTiFlashReplica,
        ti_flash_replica: Some(tiflash_replica_spec),
        ..Default::default()
    })))
}

/// `AlterTableSpec: set hypo tiFlash replica LengthNum LocationLabelList`
#[inline(always)]
fn r97<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut tiflash_replica_spec = P::new(TiFlashReplicaSpec {
        count: *p.peek::<u64>(b + 4)?,
        labels: p.get::<Vec<Str>>(b + 5)?,
        hypo: true,
    });
    Ok(Val::AlterTableSpec(P::new(AlterTableSpec {
        tp: AlterTableType::SetTiFlashReplica,
        ti_flash_replica: Some(tiflash_replica_spec),
        ..Default::default()
    })))
}

/// `AlterTableSpec: convert to CharsetKw CharsetName OptCollate`
#[inline(always)]
fn r98<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut op = P::new(AlterTableSpec {
        tp: AlterTableType::Option,
        options: vec![TableOption {
            tp: TableOptionType::Charset,
            str_value: p.ident(b + 3)?,
            uint_value: 1,
            ..Default::default()
        }],
        ..Default::default()
    });
    if !p.ident_ref(b + 4)?.is_empty() {
        op.options.push(TableOption {
            tp: TableOptionType::Collate,
            str_value: p.ident(b + 4)?,
            ..Default::default()
        });
    }
    Ok(Val::AlterTableSpec(op))
}

/// `AlterTableSpec: convert to CharsetKw defaultKwd OptCollate`
#[inline(always)]
fn r99<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut op = P::new(AlterTableSpec {
        tp: AlterTableType::Option,
        options: vec![TableOption {
            tp: TableOptionType::Charset,
            default: true,
            uint_value: 1,
            ..Default::default()
        }],
        ..Default::default()
    });
    if !p.ident_ref(b + 4)?.is_empty() {
        op.options.push(TableOption {
            tp: TableOptionType::Collate,
            str_value: p.ident(b + 4)?,
            ..Default::default()
        });
    }
    Ok(Val::AlterTableSpec(op))
}

/// `AlterTableSpec: add ColumnKeywordOpt IfNotExists ColumnDef ColumnPosition`
#[inline(always)]
fn r100<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::AlterTableSpec(P::new(AlterTableSpec {
        if_not_exists: *p.peek::<bool>(b + 2)?,
        tp: AlterTableType::AddColumns,
        new_columns: vec![p.get::<P<ColumnDef>>(b + 3)?.into_inner()],
        position: Some(p.get::<P<ColumnPosition>>(b + 4)?),
        ..Default::default()
    })))
}

/// `AlterTableSpec: add ColumnKeywordOpt IfNotExists '(' TableElementList ')'`
#[inline(always)]
fn r101<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut tes = p.get::<Vec<Val>>(b + 4)?;
    let mut column_defs: Vec<ColumnDef> = Default::default();
    let mut constraints: Vec<Constraint> = Default::default();
    for mut te in tes {
        match te {
            Val::ColumnDef(mut te) => {
                column_defs.push(te.into_inner());
            }
            Val::Constraint(mut te) => {
                constraints.push(te.into_inner());
            }
            _ => {}
        }
    }
    Ok(Val::AlterTableSpec(P::new(AlterTableSpec {
        if_not_exists: *p.peek::<bool>(b + 2)?,
        tp: AlterTableType::AddColumns,
        new_columns: column_defs,
        new_constraints: constraints,
        ..Default::default()
    })))
}

/// `AlterTableSpec: add ConstraintWithColumnarIndex`
#[inline(always)]
fn r102<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut constraint = p.get::<P<Constraint>>(b + 1)?;
    Ok(Val::AlterTableSpec(P::new(AlterTableSpec {
        tp: AlterTableType::AddConstraint,
        constraint: Some(constraint),
        ..Default::default()
    })))
}

/// `AlterTableSpec: add partition IfNotExists NoWriteToBinLogAliasOpt PartitionDefinitionListOpt`
#[inline(always)]
fn r103<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut defs: Vec<PartitionDefinition> = Default::default();
    if !p.is_nil(b + 4) {
        defs = p.get::<Vec<PartitionDefinition>>(b + 4)?;
    }
    let mut no_write_to_binlog = *p.peek::<bool>(b + 3)?;
    if no_write_to_binlog {
        let e = p.errorf(
            "The NO_WRITE_TO_BINLOG option is parsed but ignored for now.",
            &[],
        );
        p.append_error(e);
        p.last_error_as_warn();
    }
    Ok(Val::AlterTableSpec(P::new(AlterTableSpec {
        if_not_exists: *p.peek::<bool>(b + 2)?,
        no_write_to_binlog: no_write_to_binlog,
        tp: AlterTableType::AddPartitions,
        part_definitions: defs,
        ..Default::default()
    })))
}

/// `AlterTableSpec: add partition IfNotExists NoWriteToBinLogAliasOpt partitions NUM`
#[inline(always)]
fn r104<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut no_write_to_binlog = *p.peek::<bool>(b + 3)?;
    if no_write_to_binlog {
        let e = p.errorf(
            "The NO_WRITE_TO_BINLOG option is parsed but ignored for now.",
            &[],
        );
        p.append_error(e);
        p.last_error_as_warn();
    }
    Ok(Val::AlterTableSpec(P::new(AlterTableSpec {
        if_not_exists: *p.peek::<bool>(b + 2)?,
        no_write_to_binlog: no_write_to_binlog,
        tp: AlterTableType::AddPartitions,
        num: get_uint64_from_num(p.raw(b + 5)),
        ..Default::default()
    })))
}

/// `AlterTableSpec: last partition less than '(' BitExpr ')' NoWriteToBinLogAliasOpt`
#[inline(always)]
fn r105<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut no_write_to_binlog = *p.peek::<bool>(b + 7)?;
    if no_write_to_binlog {
        let e = p.errorf(
            "The NO_WRITE_TO_BINLOG option is parsed but ignored for now.",
            &[],
        );
        p.append_error(e);
        p.last_error_as_warn();
    }
    let mut partition_method = PartitionMethod {
        expr: Some(p.get::<Expr>(b + 5)?),
        ..Default::default()
    };
    let mut start_offset = (p.begin as i64);
    let mut end_offset = (p.look as i64);
    Ok(Val::AlterTableSpec(P::new(AlterTableSpec {
        no_write_to_binlog: no_write_to_binlog,
        tp: AlterTableType::AddLastPartition,
        partition: Some(P::new(PartitionOptions {
            partition_method: partition_method,
            ..Default::default()
        })),
        ..Default::default()
    })))
}

/// `AlterTableSpec: add statsExtended IfNotExists Identifier StatsType '(' ColumnNameList ')'`
#[inline(always)]
fn r106<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut stats_spec = P::new(StatisticsSpec {
        stats_name: p.ident(b + 3)?,
        stats_type: *p.peek::<u8>(b + 4)?,
        columns: p.get::<Vec<ColumnName>>(b + 6)?,
    });
    Ok(Val::AlterTableSpec(P::new(AlterTableSpec {
        tp: AlterTableType::AddStatistics,
        if_not_exists: *p.peek::<bool>(b + 2)?,
        statistics: Some(stats_spec),
        ..Default::default()
    })))
}

/// `AlterTableSpec: add masking Type ColumnOptionListOpt ColumnPosition`
#[inline(always)]
fn r107<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut col_def = P::new(ColumnDef {
        name: P::new(ColumnName {
            name: CiStr::from_static("masking"),
            ..Default::default()
        }),
        tp: Some(p.get::<P<FieldType>>(b + 2)?),
        options: p.get::<ColumnOptionList>(b + 3)?.options,
    });
    if let Err(err) = col_def.validate() {
        let e = err;
        p.append_error(e);
        return Err(Abort);
    }
    Ok(Val::AlterTableSpec(P::new(AlterTableSpec {
        if_not_exists: false,
        tp: AlterTableType::AddColumns,
        new_columns: vec![col_def.into_inner()],
        position: Some(p.get::<P<ColumnPosition>>(b + 4)?),
        ..Default::default()
    })))
}

/// `AlterTableSpec: add masking serial ColumnOptionListOpt ColumnPosition`
#[inline(always)]
fn r108<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut tp = P::new(FieldType::new(mysql::TYPE_LONGLONG));
    let mut options = vec![
        ColumnOption {
            tp: ColumnOptionType::NotNull,
            ..Default::default()
        },
        ColumnOption {
            tp: ColumnOptionType::AutoIncrement,
            ..Default::default()
        },
        ColumnOption {
            tp: ColumnOptionType::UniqKey,
            ..Default::default()
        },
    ];
    options.extend(p.get::<ColumnOptionList>(b + 3)?.options);
    tp.add_flag(mysql::UNSIGNED_FLAG);
    let mut col_def = P::new(ColumnDef {
        name: P::new(ColumnName {
            name: CiStr::from_static("masking"),
            ..Default::default()
        }),
        tp: Some(tp),
        options: options,
    });
    if let Err(err) = col_def.validate() {
        let e = err;
        p.append_error(e);
        return Err(Abort);
    }
    Ok(Val::AlterTableSpec(P::new(AlterTableSpec {
        if_not_exists: false,
        tp: AlterTableType::AddColumns,
        new_columns: vec![col_def.into_inner()],
        position: Some(p.get::<P<ColumnPosition>>(b + 4)?),
        ..Default::default()
    })))
}

/// `AlterTableSpec: add masking policy PolicyName on '(' Identifier ')' as Expression MaskingPolicyRestrictOnOpt MaskingPolicyStateOpt`
#[inline(always)]
fn r109<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut state = p.get::<P<MaskingPolicyState>>(b + 11)?;
    Ok(Val::AlterTableSpec(P::new(AlterTableSpec {
        tp: AlterTableType::AddMaskingPolicy,
        masking_policy_name: p.ci(b + 3)?,
        masking_policy_column: Some(P::new(ColumnName {
            name: p.ci(b + 6)?,
            ..Default::default()
        })),
        masking_policy_expr: Some(p.get::<Expr>(b + 9)?),
        masking_policy_restrict_ops: *p.peek::<MaskingPolicyRestrictOps>(b + 10)?,
        masking_policy_state: state.into_inner(),
        ..Default::default()
    })))
}

/// `AlterTableSpec: enable masking policy PolicyName`
#[inline(always)]
fn r110<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::AlterTableSpec(P::new(AlterTableSpec {
        tp: AlterTableType::EnableMaskingPolicy,
        masking_policy_name: p.ci(b + 3)?,
        ..Default::default()
    })))
}

/// `AlterTableSpec: disable masking policy PolicyName`
#[inline(always)]
fn r111<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::AlterTableSpec(P::new(AlterTableSpec {
        tp: AlterTableType::DisableMaskingPolicy,
        masking_policy_name: p.ci(b + 3)?,
        ..Default::default()
    })))
}

/// `AlterTableSpec: drop masking policy PolicyName`
#[inline(always)]
fn r112<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::AlterTableSpec(P::new(AlterTableSpec {
        tp: AlterTableType::DropMaskingPolicy,
        masking_policy_name: p.ci(b + 3)?,
        ..Default::default()
    })))
}

/// `AlterTableSpec: drop masking RestrictOrCascadeOpt`
#[inline(always)]
fn r113<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::AlterTableSpec(P::new(AlterTableSpec {
        if_exists: false,
        tp: AlterTableType::DropColumn,
        old_column_name: Some(P::new(ColumnName {
            name: CiStr::from_static("masking"),
            ..Default::default()
        })),
        ..Default::default()
    })))
}

/// `AlterTableSpec: modify masking policy PolicyName set Identifier eq Expression`
#[inline(always)]
fn r114<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    if !(equal_fold(p.ident_ref(b + 5)?, "expression")) {
        let e = p.errorf(
            "unsupported masking policy modify option: %s",
            &[Arg::S(bytes(p.ident_ref(b + 5)?))],
        );
        p.append_error(e);
        return Err(Abort);
    }
    Ok(Val::AlterTableSpec(P::new(AlterTableSpec {
        tp: AlterTableType::ModifyMaskingPolicyExpression,
        masking_policy_name: p.ci(b + 3)?,
        masking_policy_expr: Some(p.get::<Expr>(b + 7)?),
        ..Default::default()
    })))
}

/// `AlterTableSpec: modify masking Type ColumnOptionListOpt ColumnPosition`
#[inline(always)]
fn r115<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut col_def = P::new(ColumnDef {
        name: P::new(ColumnName {
            name: CiStr::from_static("masking"),
            ..Default::default()
        }),
        tp: Some(p.get::<P<FieldType>>(b + 2)?),
        options: p.get::<ColumnOptionList>(b + 3)?.options,
    });
    if let Err(err) = col_def.validate() {
        let e = err;
        p.append_error(e);
        return Err(Abort);
    }
    Ok(Val::AlterTableSpec(P::new(AlterTableSpec {
        if_exists: false,
        tp: AlterTableType::ModifyColumn,
        new_columns: vec![col_def.into_inner()],
        position: Some(p.get::<P<ColumnPosition>>(b + 4)?),
        ..Default::default()
    })))
}

/// `AlterTableSpec: modify masking serial ColumnOptionListOpt ColumnPosition`
#[inline(always)]
fn r116<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut tp = P::new(FieldType::new(mysql::TYPE_LONGLONG));
    let mut options = vec![
        ColumnOption {
            tp: ColumnOptionType::NotNull,
            ..Default::default()
        },
        ColumnOption {
            tp: ColumnOptionType::AutoIncrement,
            ..Default::default()
        },
        ColumnOption {
            tp: ColumnOptionType::UniqKey,
            ..Default::default()
        },
    ];
    options.extend(p.get::<ColumnOptionList>(b + 3)?.options);
    tp.add_flag(mysql::UNSIGNED_FLAG);
    let mut col_def = P::new(ColumnDef {
        name: P::new(ColumnName {
            name: CiStr::from_static("masking"),
            ..Default::default()
        }),
        tp: Some(tp),
        options: options,
    });
    if let Err(err) = col_def.validate() {
        let e = err;
        p.append_error(e);
        return Err(Abort);
    }
    Ok(Val::AlterTableSpec(P::new(AlterTableSpec {
        if_exists: false,
        tp: AlterTableType::ModifyColumn,
        new_columns: vec![col_def.into_inner()],
        position: Some(p.get::<P<ColumnPosition>>(b + 4)?),
        ..Default::default()
    })))
}

/// `AlterTableSpec: modify masking policy PolicyName set restrict on '(' MaskingPolicyRestrictOperationList ')'`
#[inline(always)]
fn r117<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::AlterTableSpec(P::new(AlterTableSpec {
        tp: AlterTableType::ModifyMaskingPolicyRestrictOn,
        masking_policy_name: p.ci(b + 3)?,
        masking_policy_restrict_ops: *p.peek::<MaskingPolicyRestrictOps>(b + 8)?,
        ..Default::default()
    })))
}

/// `AlterTableSpec: modify masking policy PolicyName set restrict on none`
#[inline(always)]
fn r118<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::AlterTableSpec(P::new(AlterTableSpec {
        tp: AlterTableType::ModifyMaskingPolicyRestrictOn,
        masking_policy_name: p.ci(b + 3)?,
        masking_policy_restrict_ops: MaskingPolicyRestrictOps::NONE,
        ..Default::default()
    })))
}

/// `AlterTableSpec: AttributesOpt`
#[inline(always)]
fn r119<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::AlterTableSpec(P::new(AlterTableSpec {
        tp: AlterTableType::Attributes,
        attributes_spec: Some(p.get::<P<AttributesSpec>>(b)?),
        ..Default::default()
    })))
}

/// `AlterTableSpec: StatsOptionsOpt`
#[inline(always)]
fn r120<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::AlterTableSpec(P::new(AlterTableSpec {
        tp: AlterTableType::StatsOptions,
        stats_options_spec: Some(p.get::<P<StatsOptionsSpec>>(b)?),
        ..Default::default()
    })))
}

/// `AlterTableSpec: check partition AllOrPartitionNameList`
#[inline(always)]
fn r121<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let e = p.errorf(
        "The CHECK PARTITIONING clause is parsed but not implement yet.",
        &[],
    );
    p.append_error(e);
    p.last_error_as_warn();
    let mut ret = P::new(AlterTableSpec {
        tp: AlterTableType::CheckPartitions,
        ..Default::default()
    });
    if p.is_nil(b + 2) {
        ret.on_all_partitions = true;
    } else {
        ret.partition_names = p.get::<Vec<CiStr>>(b + 2)?;
    }
    Ok(Val::AlterTableSpec(ret))
}

/// `AlterTableSpec: coalesce partition NoWriteToBinLogAliasOpt NUM`
#[inline(always)]
fn r122<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut no_write_to_binlog = *p.peek::<bool>(b + 2)?;
    if no_write_to_binlog {
        let e = p.errorf(
            "The NO_WRITE_TO_BINLOG option is parsed but ignored for now.",
            &[],
        );
        p.append_error(e);
        p.last_error_as_warn();
    }
    Ok(Val::AlterTableSpec(P::new(AlterTableSpec {
        tp: AlterTableType::CoalescePartitions,
        no_write_to_binlog: no_write_to_binlog,
        num: get_uint64_from_num(p.raw(b + 3)),
        ..Default::default()
    })))
}

/// `AlterTableSpec: drop ColumnKeywordOpt IfExists ColumnName RestrictOrCascadeOpt`
#[inline(always)]
fn r123<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::AlterTableSpec(P::new(AlterTableSpec {
        if_exists: *p.peek::<bool>(b + 2)?,
        tp: AlterTableType::DropColumn,
        old_column_name: Some(p.get::<P<ColumnName>>(b + 3)?),
        ..Default::default()
    })))
}

/// `AlterTableSpec: drop primary key`
#[inline(always)]
fn r124<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::AlterTableSpec(P::new(AlterTableSpec {
        tp: AlterTableType::DropPrimaryKey,
        ..Default::default()
    })))
}

/// `AlterTableSpec: drop partition IfExists PartitionNameList`
#[inline(always)]
fn r125<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::AlterTableSpec(P::new(AlterTableSpec {
        if_exists: *p.peek::<bool>(b + 2)?,
        tp: AlterTableType::DropPartition,
        partition_names: p.get::<Vec<CiStr>>(b + 3)?,
        ..Default::default()
    })))
}

/// `AlterTableSpec: first partition less than '(' BitExpr ')' IfExists`
#[inline(always)]
fn r126<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut partition_method = PartitionMethod {
        expr: Some(p.get::<Expr>(b + 5)?),
        ..Default::default()
    };
    let mut start_offset = (p.begin as i64);
    let mut end_offset = (p.look as i64);
    Ok(Val::AlterTableSpec(P::new(AlterTableSpec {
        if_exists: *p.peek::<bool>(b + 7)?,
        tp: AlterTableType::DropFirstPartition,
        partition: Some(P::new(PartitionOptions {
            partition_method: partition_method,
            ..Default::default()
        })),
        ..Default::default()
    })))
}

/// `AlterTableSpec: drop statsExtended IfExists Identifier`
#[inline(always)]
fn r127<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut stats_spec = P::new(StatisticsSpec {
        stats_name: p.ident(b + 3)?,
        ..Default::default()
    });
    Ok(Val::AlterTableSpec(P::new(AlterTableSpec {
        tp: AlterTableType::DropStatistics,
        if_exists: *p.peek::<bool>(b + 2)?,
        statistics: Some(stats_spec),
        ..Default::default()
    })))
}

/// `AlterTableSpec: exchange partition Identifier with tableKwd TableName WithValidationOpt`
#[inline(always)]
fn r128<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::AlterTableSpec(P::new(AlterTableSpec {
        tp: AlterTableType::ExchangePartition,
        partition_names: vec![p.ci(b + 2)?],
        new_table: Some(p.get::<P<TableName>>(b + 5)?),
        with_validation: *p.peek::<bool>(b + 6)?,
        ..Default::default()
    })))
}

/// `AlterTableSpec: truncate partition AllOrPartitionNameList`
#[inline(always)]
fn r129<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut ret = P::new(AlterTableSpec {
        tp: AlterTableType::TruncatePartition,
        ..Default::default()
    });
    if p.is_nil(b + 2) {
        ret.on_all_partitions = true;
    } else {
        ret.partition_names = p.get::<Vec<CiStr>>(b + 2)?;
    }
    Ok(Val::AlterTableSpec(ret))
}

/// `AlterTableSpec: optimize partition NoWriteToBinLogAliasOpt AllOrPartitionNameList`
#[inline(always)]
fn r130<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut ret = P::new(AlterTableSpec {
        no_write_to_binlog: *p.peek::<bool>(b + 2)?,
        tp: AlterTableType::OptimizePartition,
        ..Default::default()
    });
    if p.is_nil(b + 3) {
        ret.on_all_partitions = true;
    } else {
        ret.partition_names = p.get::<Vec<CiStr>>(b + 3)?;
    }
    Ok(Val::AlterTableSpec(ret))
}

/// `AlterTableSpec: repair partition NoWriteToBinLogAliasOpt AllOrPartitionNameList`
#[inline(always)]
fn r131<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut ret = P::new(AlterTableSpec {
        no_write_to_binlog: *p.peek::<bool>(b + 2)?,
        tp: AlterTableType::RepairPartition,
        ..Default::default()
    });
    if p.is_nil(b + 3) {
        ret.on_all_partitions = true;
    } else {
        ret.partition_names = p.get::<Vec<CiStr>>(b + 3)?;
    }
    Ok(Val::AlterTableSpec(ret))
}

/// `AlterTableSpec: importKwd partition AllOrPartitionNameList tablespace`
#[inline(always)]
fn r132<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut yy = Val::None;
    let mut ret = P::new(AlterTableSpec {
        tp: AlterTableType::ImportPartitionTablespace,
        ..Default::default()
    });
    if p.is_nil(b + 2) {
        ret.on_all_partitions = true;
    } else {
        ret.partition_names = p.get::<Vec<CiStr>>(b + 2)?;
    }
    yy = Val::AlterTableSpec(ret);
    let e = p.errorf(
        "The IMPORT PARTITION TABLESPACE clause is parsed but ignored by all storage engines.",
        &[],
    );
    p.append_error(e);
    p.last_error_as_warn();
    Ok(yy)
}

/// `AlterTableSpec: discard partition AllOrPartitionNameList tablespace`
#[inline(always)]
fn r133<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut yy = Val::None;
    let mut ret = P::new(AlterTableSpec {
        tp: AlterTableType::DiscardPartitionTablespace,
        ..Default::default()
    });
    if p.is_nil(b + 2) {
        ret.on_all_partitions = true;
    } else {
        ret.partition_names = p.get::<Vec<CiStr>>(b + 2)?;
    }
    yy = Val::AlterTableSpec(ret);
    let e = p.errorf(
        "The DISCARD PARTITION TABLESPACE clause is parsed but ignored by all storage engines.",
        &[],
    );
    p.append_error(e);
    p.last_error_as_warn();
    Ok(yy)
}

/// `AlterTableSpec: importKwd tablespace`
#[inline(always)]
fn r134<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut yy = Val::None;
    let mut ret = P::new(AlterTableSpec {
        tp: AlterTableType::ImportTablespace,
        ..Default::default()
    });
    yy = Val::AlterTableSpec(ret);
    let e = p.errorf(
        "The IMPORT TABLESPACE clause is parsed but ignored by all storage engines.",
        &[],
    );
    p.append_error(e);
    p.last_error_as_warn();
    Ok(yy)
}

/// `AlterTableSpec: discard tablespace`
#[inline(always)]
fn r135<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut yy = Val::None;
    let mut ret = P::new(AlterTableSpec {
        tp: AlterTableType::DiscardTablespace,
        ..Default::default()
    });
    yy = Val::AlterTableSpec(ret);
    let e = p.errorf(
        "The DISCARD TABLESPACE clause is parsed but ignored by all storage engines.",
        &[],
    );
    p.append_error(e);
    p.last_error_as_warn();
    Ok(yy)
}

/// `AlterTableSpec: rebuild partition NoWriteToBinLogAliasOpt AllOrPartitionNameList`
#[inline(always)]
fn r136<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut ret = P::new(AlterTableSpec {
        tp: AlterTableType::RebuildPartition,
        no_write_to_binlog: *p.peek::<bool>(b + 2)?,
        ..Default::default()
    });
    if p.is_nil(b + 3) {
        ret.on_all_partitions = true;
    } else {
        ret.partition_names = p.get::<Vec<CiStr>>(b + 3)?;
    }
    Ok(Val::AlterTableSpec(ret))
}

/// `AlterTableSpec: drop KeyOrIndex IfExists Identifier`
#[inline(always)]
fn r137<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::AlterTableSpec(P::new(AlterTableSpec {
        if_exists: *p.peek::<bool>(b + 2)?,
        tp: AlterTableType::DropIndex,
        name: p.ident(b + 3)?,
        ..Default::default()
    })))
}

/// `AlterTableSpec: drop foreign key Symbol`
#[inline(always)]
fn r138<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::AlterTableSpec(P::new(AlterTableSpec {
        tp: AlterTableType::DropForeignKey,
        name: p.ident(b + 3)?,
        ..Default::default()
    })))
}

/// `AlterTableSpec: order by AlterOrderList`
#[inline(always)]
fn r139<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::AlterTableSpec(P::new(AlterTableSpec {
        tp: AlterTableType::OrderByColumns,
        order_by_list: p.get::<Vec<AlterOrderItem>>(b + 2)?,
        ..Default::default()
    })))
}

/// `AlterTableSpec: disable keys`
#[inline(always)]
fn r140<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::AlterTableSpec(P::new(AlterTableSpec {
        tp: AlterTableType::DisableKeys,
        ..Default::default()
    })))
}

/// `AlterTableSpec: enable keys`
#[inline(always)]
fn r141<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::AlterTableSpec(P::new(AlterTableSpec {
        tp: AlterTableType::EnableKeys,
        ..Default::default()
    })))
}

/// `AlterTableSpec: modify ColumnKeywordOpt IfExists ColumnDef ColumnPosition`
#[inline(always)]
fn r142<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::AlterTableSpec(P::new(AlterTableSpec {
        if_exists: *p.peek::<bool>(b + 2)?,
        tp: AlterTableType::ModifyColumn,
        new_columns: vec![p.get::<P<ColumnDef>>(b + 3)?.into_inner()],
        position: Some(p.get::<P<ColumnPosition>>(b + 4)?),
        ..Default::default()
    })))
}

/// `AlterTableSpec: change ColumnKeywordOpt IfExists ColumnName ColumnDef ColumnPosition`
#[inline(always)]
fn r143<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::AlterTableSpec(P::new(AlterTableSpec {
        if_exists: *p.peek::<bool>(b + 2)?,
        tp: AlterTableType::ChangeColumn,
        old_column_name: Some(p.get::<P<ColumnName>>(b + 3)?),
        new_columns: vec![p.get::<P<ColumnDef>>(b + 4)?.into_inner()],
        position: Some(p.get::<P<ColumnPosition>>(b + 5)?),
        ..Default::default()
    })))
}

/// `AlterTableSpec: alter ColumnKeywordOpt ColumnName set defaultKwd SignedLiteral`
#[inline(always)]
fn r144<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut option = P::new(ColumnOption {
        expr: Some(p.get::<Expr>(b + 5)?),
        ..Default::default()
    });
    let mut col_def = P::new(ColumnDef {
        name: p.get::<P<ColumnName>>(b + 2)?,
        options: vec![option.into_inner()],
        tp: Default::default(),
    });
    Ok(Val::AlterTableSpec(P::new(AlterTableSpec {
        tp: AlterTableType::AlterColumn,
        new_columns: vec![col_def.into_inner()],
        ..Default::default()
    })))
}

/// `AlterTableSpec: alter ColumnKeywordOpt ColumnName set defaultKwd '(' Expression ')'`
#[inline(always)]
fn r145<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut option = P::new(ColumnOption {
        expr: Some(p.get::<Expr>(b + 6)?),
        ..Default::default()
    });
    let mut col_def = P::new(ColumnDef {
        name: p.get::<P<ColumnName>>(b + 2)?,
        options: vec![option.into_inner()],
        tp: Default::default(),
    });
    Ok(Val::AlterTableSpec(P::new(AlterTableSpec {
        tp: AlterTableType::AlterColumn,
        new_columns: vec![col_def.into_inner()],
        ..Default::default()
    })))
}

/// `AlterTableSpec: alter ColumnKeywordOpt ColumnName drop defaultKwd`
#[inline(always)]
fn r146<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut col_def = P::new(ColumnDef {
        name: p.get::<P<ColumnName>>(b + 2)?,
        tp: Default::default(),
        options: Default::default(),
    });
    Ok(Val::AlterTableSpec(P::new(AlterTableSpec {
        tp: AlterTableType::AlterColumn,
        new_columns: vec![col_def.into_inner()],
        ..Default::default()
    })))
}

/// `AlterTableSpec: rename column Identifier to Identifier`
#[inline(always)]
fn r147<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut old_col_name = P::new(ColumnName {
        name: p.ci(b + 2)?,
        ..Default::default()
    });
    let mut new_col_name = P::new(ColumnName {
        name: p.ci(b + 4)?,
        ..Default::default()
    });
    Ok(Val::AlterTableSpec(P::new(AlterTableSpec {
        tp: AlterTableType::RenameColumn,
        old_column_name: Some(old_col_name),
        new_column_name: Some(new_col_name),
        ..Default::default()
    })))
}

/// `AlterTableSpec: rename to TableName`
#[inline(always)]
fn r148<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::AlterTableSpec(P::new(AlterTableSpec {
        tp: AlterTableType::RenameTable,
        new_table: Some(p.get::<P<TableName>>(b + 2)?),
        ..Default::default()
    })))
}

/// `AlterTableSpec: rename KeyOrIndex Identifier to Identifier`
#[inline(always)]
fn r151<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::AlterTableSpec(P::new(AlterTableSpec {
        tp: AlterTableType::RenameIndex,
        from_key: p.ci(b + 2)?,
        to_key: p.ci(b + 4)?,
        ..Default::default()
    })))
}

/// `AlterTableSpec: LockClause`
#[inline(always)]
fn r152<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::AlterTableSpec(P::new(AlterTableSpec {
        tp: AlterTableType::Lock,
        lock_type: *p.peek::<LockType>(b)?,
        ..Default::default()
    })))
}

/// `AlterTableSpec: Writeable`
#[inline(always)]
fn r153<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::AlterTableSpec(P::new(AlterTableSpec {
        tp: AlterTableType::Writeable,
        writeable: *p.peek::<bool>(b)?,
        ..Default::default()
    })))
}

/// `AlterTableSpec: AlgorithmClause`
#[inline(always)]
fn r154<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::AlterTableSpec(P::new(AlterTableSpec {
        tp: AlterTableType::Algorithm,
        algorithm: *p.peek::<AlgorithmType>(b)?,
        ..Default::default()
    })))
}

/// `AlterTableSpec: force`
#[inline(always)]
fn r155<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::AlterTableSpec(P::new(AlterTableSpec {
        tp: AlterTableType::Force,
        ..Default::default()
    })))
}

/// `AlterTableSpec: with validation`
#[inline(always)]
fn r156<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::AlterTableSpec(P::new(AlterTableSpec {
        tp: AlterTableType::WithValidation,
        ..Default::default()
    })))
}

/// `AlterTableSpec: without validation`
#[inline(always)]
fn r157<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::AlterTableSpec(P::new(AlterTableSpec {
        tp: AlterTableType::WithoutValidation,
        ..Default::default()
    })))
}

/// `AlterTableSpec: secondaryLoad`
#[inline(always)]
fn r158<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut yy = Val::None;
    yy = Val::AlterTableSpec(P::new(AlterTableSpec {
        tp: AlterTableType::SecondaryLoad,
        ..Default::default()
    }));
    let e = p.errorf(
        "The SECONDARY_LOAD clause is parsed but not implement yet.",
        &[],
    );
    p.append_error(e);
    p.last_error_as_warn();
    Ok(yy)
}

/// `AlterTableSpec: secondaryUnload`
#[inline(always)]
fn r159<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut yy = Val::None;
    yy = Val::AlterTableSpec(P::new(AlterTableSpec {
        tp: AlterTableType::SecondaryUnload,
        ..Default::default()
    }));
    let e = p.errorf(
        "The SECONDARY_UNLOAD VALIDATION clause is parsed but not implement yet.",
        &[],
    );
    p.append_error(e);
    p.last_error_as_warn();
    Ok(yy)
}

/// `AlterTableSpec: alter CheckConstraintKeyword Identifier EnforcedOrNot`
#[inline(always)]
fn r160<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut c = P::new(Constraint {
        name: p.ident(b + 2)?,
        enforced: *p.peek::<bool>(b + 3)?,
        ..Default::default()
    });
    Ok(Val::AlterTableSpec(P::new(AlterTableSpec {
        tp: AlterTableType::AlterCheck,
        constraint: Some(c),
        ..Default::default()
    })))
}

/// `AlterTableSpec: drop CheckConstraintKeyword Identifier`
#[inline(always)]
fn r161<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut c = P::new(Constraint {
        name: p.ident(b + 2)?,
        ..Default::default()
    });
    Ok(Val::AlterTableSpec(P::new(AlterTableSpec {
        tp: AlterTableType::DropCheck,
        constraint: Some(c),
        ..Default::default()
    })))
}

/// `AlterTableSpec: alter index Identifier IndexInvisible`
#[inline(always)]
fn r162<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::AlterTableSpec(P::new(AlterTableSpec {
        tp: AlterTableType::IndexInvisible,
        index_name: p.ci(b + 2)?,
        visibility: *p.peek::<IndexVisibility>(b + 3)?,
        ..Default::default()
    })))
}

/// `AlterTableSpec: cache`
#[inline(always)]
fn r163<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::AlterTableSpec(P::new(AlterTableSpec {
        tp: AlterTableType::Cache,
        ..Default::default()
    })))
}

/// `AlterTableSpec: nocache`
#[inline(always)]
fn r164<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::AlterTableSpec(P::new(AlterTableSpec {
        tp: AlterTableType::NoCache,
        ..Default::default()
    })))
}

/// `ReorganizePartitionRuleOpt: `
#[inline(always)]
fn r165<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut ret = P::new(AlterTableSpec {
        tp: AlterTableType::ReorganizePartition,
        on_all_partitions: true,
        ..Default::default()
    });
    Ok(Val::AlterTableSpec(ret))
}

/// `ReorganizePartitionRuleOpt: PartitionNameList into '(' PartitionDefinitionList ')'`
#[inline(always)]
fn r166<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut ret = P::new(AlterTableSpec {
        tp: AlterTableType::ReorganizePartition,
        partition_names: p.get::<Vec<CiStr>>(b)?,
        part_definitions: p.get::<Vec<PartitionDefinition>>(b + 3)?,
        ..Default::default()
    });
    Ok(Val::AlterTableSpec(ret))
}

/// `WithValidationOpt: `
#[inline(always)]
fn r169<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Bool(true))
}

/// `WithValidation: without validation`
#[inline(always)]
fn r172<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Bool(false))
}

/// `WithClustered: clustered`
#[inline(always)]
fn r173<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::PrimaryKeyType(PrimaryKeyType::Clustered))
}

/// `WithClustered: nonclustered`
#[inline(always)]
fn r174<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::PrimaryKeyType(PrimaryKeyType::NonClustered))
}

/// `GlobalOrLocalOpt: `
#[inline(always)]
fn r175<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Ident("".as_bytes()))
}

/// `GlobalOrLocalOpt: global`
#[inline(always)]
fn r177<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Ident("Global".as_bytes()))
}

/// `AlgorithmClause: algorithm EqOpt defaultKwd`
#[inline(always)]
fn r178<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::AlgorithmType(AlgorithmType::Default))
}

/// `AlgorithmClause: algorithm EqOpt copyKwd`
#[inline(always)]
fn r179<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::AlgorithmType(AlgorithmType::Copy))
}

/// `AlgorithmClause: algorithm EqOpt inplace`
#[inline(always)]
fn r180<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::AlgorithmType(AlgorithmType::Inplace))
}

/// `AlgorithmClause: algorithm EqOpt instant`
#[inline(always)]
fn r181<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::AlgorithmType(AlgorithmType::Instant))
}

/// `AlgorithmClause: algorithm EqOpt identifier`
#[inline(always)]
fn r182<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let e = errs::ERR_UNKNOWN_ALTER_ALGORITHM.with(&[Arg::S(bytes(p.ident_ref(b)?))]);
    p.append_error(e);
    return Err(Abort);
    Ok(p.take(b))
}

/// `LockClause: lock EqOpt defaultKwd`
#[inline(always)]
fn r183<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::LockType(LockType::Default))
}

/// `LockClause: lock EqOpt Identifier`
#[inline(always)]
fn r184<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut yy = Val::None;
    let mut id = to_upper(p.ident_ref(b + 2)?);
    if same(&id, "NONE") {
        yy = Val::LockType(LockType::None);
    } else if same(&id, "SHARED") {
        yy = Val::LockType(LockType::Shared);
    } else if same(&id, "EXCLUSIVE") {
        yy = Val::LockType(LockType::Exclusive);
    } else {
        let e = errs::ERR_UNKNOWN_ALTER_LOCK.with(&[Arg::S(bytes(p.ident_ref(b + 2)?))]);
        p.append_error(e);
        return Err(Abort);
    }
    Ok(yy)
}

/// `ColumnPosition: `
#[inline(always)]
fn r193<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::ColumnPosition(P::new(ColumnPosition {
        tp: ColumnPositionType::None,
        ..Default::default()
    })))
}

/// `ColumnPosition: first`
#[inline(always)]
fn r194<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::ColumnPosition(P::new(ColumnPosition {
        tp: ColumnPositionType::First,
        ..Default::default()
    })))
}

/// `ColumnPosition: after ColumnName`
#[inline(always)]
fn r195<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::ColumnPosition(P::new(ColumnPosition {
        tp: ColumnPositionType::After,
        relative_column: Some(p.get::<P<ColumnName>>(b + 1)?),
    })))
}

/// `AlterTableSpecListOpt: `
#[inline(always)]
fn r196<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::AlterTableSpecList(Vec::new()))
}

/// `AlterTableSpecList: AlterTableSpec`
#[inline(always)]
fn r198<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::AlterTableSpecList(vec![
        p.get::<P<AlterTableSpec>>(b)?.into_inner(),
    ]))
}

/// `AlterTableSpecList: AlterTableSpecList ',' AlterTableSpec`
#[inline(always)]
fn r199<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::AlterTableSpecList(pushed(
        p.get::<Vec<AlterTableSpec>>(b)?,
        p.get::<P<AlterTableSpec>>(b + 2)?.into_inner(),
    )))
}

/// `PartitionNameList: Identifier`
#[inline(always)]
fn r200<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::CiStrList(vec![p.ci(b)?]))
}

/// `PartitionNameList: PartitionNameList ',' Identifier`
#[inline(always)]
fn r201<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::CiStrList(pushed(
        p.get::<Vec<CiStr>>(b)?,
        p.ci(b + 2)?,
    )))
}

/// `ConstraintKeywordOpt: constraint Symbol`
#[inline(always)]
fn r204<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Str(p.ident(b + 1)?))
}

/// `RenameTableStmt: rename tableKwd TableToTableList`
#[inline(always)]
fn r206<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(RenameTableStmt {
        table_to_tables: p.get::<Vec<TableToTable>>(b + 2)?,
        ..Default::default()
    }))))
}

/// `TableToTableList: TableToTable`
#[inline(always)]
fn r207<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::TableToTableList(vec![
        p.get::<P<TableToTable>>(b)?.into_inner(),
    ]))
}

/// `TableToTableList: TableToTableList ',' TableToTable`
#[inline(always)]
fn r208<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::TableToTableList(pushed(
        p.get::<Vec<TableToTable>>(b)?,
        p.get::<P<TableToTable>>(b + 2)?.into_inner(),
    )))
}

/// `TableToTable: TableName to TableName`
#[inline(always)]
fn r209<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::TableToTable(P::new(TableToTable {
        old_table: p.get::<P<TableName>>(b)?,
        new_table: p.get::<P<TableName>>(b + 2)?,
    })))
}

/// `RenameUserStmt: rename user UserToUserList`
#[inline(always)]
fn r210<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(RenameUserStmt {
        user_to_users: p.get::<Vec<UserToUser>>(b + 2)?,
        ..Default::default()
    }))))
}

/// `UserToUserList: UserToUser`
#[inline(always)]
fn r211<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::UserToUserList(vec![
        p.get::<P<UserToUser>>(b)?.into_inner(),
    ]))
}

/// `UserToUserList: UserToUserList ',' UserToUser`
#[inline(always)]
fn r212<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::UserToUserList(pushed(
        p.get::<Vec<UserToUser>>(b)?,
        p.get::<P<UserToUser>>(b + 2)?.into_inner(),
    )))
}

/// `UserToUser: Username to Username`
#[inline(always)]
fn r213<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::UserToUser(P::new(UserToUser {
        old_user: p.get::<P<UserIdentity>>(b)?,
        new_user: p.get::<P<UserIdentity>>(b + 2)?,
    })))
}

/// `RecoverTableStmt: recover tableKwd by job Int64Num`
#[inline(always)]
fn r214<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(RecoverTableStmt {
        job_id: *p.peek::<i64>(b + 4)?,
        ..Default::default()
    }))))
}

/// `RecoverTableStmt: recover tableKwd TableName`
#[inline(always)]
fn r215<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(RecoverTableStmt {
        table: Some(p.get::<P<TableName>>(b + 2)?),
        ..Default::default()
    }))))
}

/// `RecoverTableStmt: recover tableKwd TableName Int64Num`
#[inline(always)]
fn r216<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(RecoverTableStmt {
        table: Some(p.get::<P<TableName>>(b + 2)?),
        job_num: *p.peek::<i64>(b + 3)?,
        ..Default::default()
    }))))
}

/// `FlashbackToTimestampStmt: flashback cluster toTimestamp stringLit`
#[inline(always)]
fn r217<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut yy = Val::None;
    yy = Val::Stmt(Stmt::from(P::new(FlashBackToTimestampStmt {
        flashback_ts: Some(Expr::from({
            let v = Val::Str(p.ident(b + 3)?);
            value_expr_with(v, "", "")?
        })),
        flashback_tso: 0,
        ..Default::default()
    })));
    Ok(yy)
}

/// `FlashbackToTimestampStmt: flashback tableKwd TableNameList toTimestamp stringLit`
#[inline(always)]
fn r218<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut yy = Val::None;
    yy = Val::Stmt(Stmt::from(P::new(FlashBackToTimestampStmt {
        tables: p.get::<Vec<TableName>>(b + 2)?,
        flashback_ts: Some(Expr::from({
            let v = Val::Str(p.ident(b + 4)?);
            value_expr_with(v, "", "")?
        })),
        flashback_tso: 0,
        ..Default::default()
    })));
    Ok(yy)
}

/// `FlashbackToTimestampStmt: flashback DatabaseSym DBName toTimestamp stringLit`
#[inline(always)]
fn r219<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut yy = Val::None;
    yy = Val::Stmt(Stmt::from(P::new(FlashBackToTimestampStmt {
        db_name: p.ci(b + 2)?,
        flashback_ts: Some(Expr::from({
            let v = Val::Str(p.ident(b + 4)?);
            value_expr_with(v, "", "")?
        })),
        flashback_tso: 0,
        ..Default::default()
    })));
    Ok(yy)
}

/// `FlashbackToTimestampStmt: flashback cluster toTSO LengthNum`
#[inline(always)]
fn r220<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    flashback_to_tso(p, b + 3, |flashback_tso, _| {
        Ok(FlashBackToTimestampStmt {
            flashback_tso,
            ..Default::default()
        })
    })
}

/// `FlashbackToTimestampStmt: flashback tableKwd TableNameList toTSO LengthNum`
#[inline(always)]
fn r221<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    flashback_to_tso(p, b + 4, |flashback_tso, p| {
        Ok(FlashBackToTimestampStmt {
            flashback_tso,
            tables: p.get(b + 2)?,
            ..Default::default()
        })
    })
}

/// `FlashbackToTimestampStmt: flashback DatabaseSym DBName toTSO LengthNum`
#[inline(always)]
fn r222<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    flashback_to_tso(p, b + 4, |flashback_tso, p| {
        Ok(FlashBackToTimestampStmt {
            flashback_tso,
            db_name: p.ci(b + 2)?,
            ..Default::default()
        })
    })
}

/// `FlashbackTableStmt: flashback tableKwd TableName FlashbackToNewName`
#[inline(always)]
fn r223<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(FlashBackTableStmt {
        table: p.get::<P<TableName>>(b + 2)?,
        new_name: p.ident(b + 3)?,
        text: Text::default(),
    }))))
}

/// `FlashbackToNewName: to Identifier`
#[inline(always)]
fn r225<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(p.take(b + 1))
}

/// `FlashbackDatabaseStmt: flashback DatabaseSym DBName FlashbackToNewName`
#[inline(always)]
fn r226<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(FlashBackDatabaseStmt {
        db_name: p.ci(b + 2)?,
        new_name: p.ident(b + 3)?,
        ..Default::default()
    }))))
}

/// `DistributeTableStmt: distribute tableKwd TableName PartitionNameListOpt rule EqOpt stringLit engine EqOpt stringLit`
#[inline(always)]
fn r227<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(DistributeTableStmt {
        table: p.get::<P<TableName>>(b + 2)?,
        partition_names: p.get::<Vec<CiStr>>(b + 3)?,
        rule: p.ident(b + 6)?,
        engine: p.ident(b + 9)?,
        timeout: Default::default(),
        text: Text::default(),
    }))))
}

/// `DistributeTableStmt: distribute tableKwd TableName PartitionNameListOpt rule EqOpt stringLit engine EqOpt stringLit timeout EqOpt stringLit`
#[inline(always)]
fn r228<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(DistributeTableStmt {
        table: p.get::<P<TableName>>(b + 2)?,
        partition_names: p.get::<Vec<CiStr>>(b + 3)?,
        rule: p.ident(b + 6)?,
        engine: p.ident(b + 9)?,
        timeout: p.ident(b + 12)?,
        text: Text::default(),
    }))))
}

/// `CancelDistributionJobStmt: cancel distribution job Int64Num`
#[inline(always)]
fn r229<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(CancelDistributionJobStmt {
        job_id: *p.peek::<i64>(b + 3)?,
        ..Default::default()
    }))))
}

/// `SplitRegionStmt: split SplitSyntaxOption tableKwd TableName PartitionNameListOpt SplitOption`
#[inline(always)]
fn r230<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(SplitRegionStmt {
        split_syntax_opt: p.get::<P<SplitSyntaxOption>>(b + 1)?,
        table: p.get::<P<TableName>>(b + 3)?,
        partition_names: p.get::<Vec<CiStr>>(b + 4)?,
        split_opt: p.get::<P<SplitOption>>(b + 5)?,
        index_name: Default::default(),
        text: Text::default(),
    }))))
}

/// `SplitRegionStmt: split SplitSyntaxOption tableKwd TableName PartitionNameListOpt index Identifier SplitOption`
#[inline(always)]
fn r231<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(SplitRegionStmt {
        split_syntax_opt: p.get::<P<SplitSyntaxOption>>(b + 1)?,
        table: p.get::<P<TableName>>(b + 3)?,
        partition_names: p.get::<Vec<CiStr>>(b + 4)?,
        index_name: p.ci(b + 6)?,
        split_opt: p.get::<P<SplitOption>>(b + 7)?,
        text: Text::default(),
    }))))
}

/// `SplitOptionBetween: between RowValue and RowValue regions Int64Num`
#[inline(always)]
fn r232<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::SplitOption(P::new(SplitOption {
        lower: p.get::<Vec<Expr>>(b + 1)?,
        upper: p.get::<Vec<Expr>>(b + 3)?,
        num: *p.peek::<i64>(b + 5)?,
        ..Default::default()
    })))
}

/// `SplitOption: SplitOptionBetween`
#[inline(always)]
fn r233<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(p.take(b))
}

/// `SplitOption: by ValuesList`
#[inline(always)]
fn r234<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::SplitOption(P::new(SplitOption {
        value_lists: p.get::<Vec<Vec<Expr>>>(b + 1)?,
        ..Default::default()
    })))
}

/// `SplitSyntaxOption: `
#[inline(always)]
fn r235<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::SplitSyntaxOption(P::new(SplitSyntaxOption::default())))
}

/// `SplitSyntaxOption: region forKwd`
#[inline(always)]
fn r236<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::SplitSyntaxOption(P::new(SplitSyntaxOption {
        has_region_for: true,
        ..Default::default()
    })))
}

/// `SplitSyntaxOption: partition`
#[inline(always)]
fn r237<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::SplitSyntaxOption(P::new(SplitSyntaxOption {
        has_partition: true,
        ..Default::default()
    })))
}

/// `SplitSyntaxOption: region forKwd partition`
#[inline(always)]
fn r238<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::SplitSyntaxOption(P::new(SplitSyntaxOption {
        has_region_for: true,
        has_partition: true,
    })))
}

/// `AnalyzeTableStmt: analyze NoWriteToBinLogAliasOpt tableKwd TableNameList AllColumnsOrPredicateColumnsOpt AnalyzeOptionListOpt`
#[inline(always)]
fn r239<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(AnalyzeTableStmt {
        table_names: p.get::<Vec<TableName>>(b + 3)?,
        no_write_to_bin_log: *p.peek::<bool>(b + 1)?,
        column_choice: *p.peek::<ColumnChoice>(b + 4)?,
        analyze_opts: p.get::<Vec<AnalyzeOpt>>(b + 5)?,
        ..Default::default()
    }))))
}

/// `AnalyzeTableStmt: analyze NoWriteToBinLogAliasOpt tableKwd TableName index IndexNameList AnalyzeOptionListOpt`
#[inline(always)]
fn r240<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(AnalyzeTableStmt {
        table_names: vec![p.get::<P<TableName>>(b + 3)?.into_inner()],
        no_write_to_bin_log: *p.peek::<bool>(b + 1)?,
        index_names: p.get::<Vec<CiStr>>(b + 5)?,
        index_flag: true,
        analyze_opts: p.get::<Vec<AnalyzeOpt>>(b + 6)?,
        ..Default::default()
    }))))
}

/// `AnalyzeTableStmt: analyze NoWriteToBinLogAliasOpt incremental tableKwd TableName index IndexNameList AnalyzeOptionListOpt`
#[inline(always)]
fn r241<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(AnalyzeTableStmt {
        table_names: vec![p.get::<P<TableName>>(b + 4)?.into_inner()],
        no_write_to_bin_log: *p.peek::<bool>(b + 1)?,
        index_names: p.get::<Vec<CiStr>>(b + 6)?,
        index_flag: true,
        incremental: true,
        analyze_opts: p.get::<Vec<AnalyzeOpt>>(b + 7)?,
        ..Default::default()
    }))))
}

/// `AnalyzeTableStmt: analyze NoWriteToBinLogAliasOpt tableKwd TableName partition PartitionNameList AllColumnsOrPredicateColumnsOpt AnalyzeOptionListOpt`
#[inline(always)]
fn r242<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(AnalyzeTableStmt {
        table_names: vec![p.get::<P<TableName>>(b + 3)?.into_inner()],
        no_write_to_bin_log: *p.peek::<bool>(b + 1)?,
        partition_names: p.get::<Vec<CiStr>>(b + 5)?,
        column_choice: *p.peek::<ColumnChoice>(b + 6)?,
        analyze_opts: p.get::<Vec<AnalyzeOpt>>(b + 7)?,
        ..Default::default()
    }))))
}

/// `AnalyzeTableStmt: analyze NoWriteToBinLogAliasOpt tableKwd TableName partition PartitionNameList index IndexNameList AnalyzeOptionListOpt`
#[inline(always)]
fn r243<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(AnalyzeTableStmt {
        table_names: vec![p.get::<P<TableName>>(b + 3)?.into_inner()],
        no_write_to_bin_log: *p.peek::<bool>(b + 1)?,
        partition_names: p.get::<Vec<CiStr>>(b + 5)?,
        index_names: p.get::<Vec<CiStr>>(b + 7)?,
        index_flag: true,
        analyze_opts: p.get::<Vec<AnalyzeOpt>>(b + 8)?,
        ..Default::default()
    }))))
}

/// `AnalyzeTableStmt: analyze NoWriteToBinLogAliasOpt incremental tableKwd TableName partition PartitionNameList index IndexNameList AnalyzeOptionListOpt`
#[inline(always)]
fn r244<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(AnalyzeTableStmt {
        table_names: vec![p.get::<P<TableName>>(b + 4)?.into_inner()],
        no_write_to_bin_log: *p.peek::<bool>(b + 1)?,
        partition_names: p.get::<Vec<CiStr>>(b + 6)?,
        index_names: p.get::<Vec<CiStr>>(b + 8)?,
        index_flag: true,
        incremental: true,
        analyze_opts: p.get::<Vec<AnalyzeOpt>>(b + 9)?,
        ..Default::default()
    }))))
}

/// `AnalyzeTableStmt: analyze NoWriteToBinLogAliasOpt tableKwd TableName update histogram on IdentList AnalyzeOptionListOpt`
#[inline(always)]
fn r245<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(AnalyzeTableStmt {
        table_names: vec![p.get::<P<TableName>>(b + 3)?.into_inner()],
        no_write_to_bin_log: *p.peek::<bool>(b + 1)?,
        column_names: p.get::<Vec<CiStr>>(b + 7)?,
        analyze_opts: p.get::<Vec<AnalyzeOpt>>(b + 8)?,
        histogram_operation: HistogramOperationType::Update,
        ..Default::default()
    }))))
}

/// `AnalyzeTableStmt: analyze NoWriteToBinLogAliasOpt tableKwd TableName drop histogram on IdentList`
#[inline(always)]
fn r246<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(AnalyzeTableStmt {
        table_names: vec![p.get::<P<TableName>>(b + 3)?.into_inner()],
        no_write_to_bin_log: *p.peek::<bool>(b + 1)?,
        column_names: p.get::<Vec<CiStr>>(b + 7)?,
        histogram_operation: HistogramOperationType::Drop,
        ..Default::default()
    }))))
}

/// `AnalyzeTableStmt: analyze NoWriteToBinLogAliasOpt tableKwd TableName columns IdentList AnalyzeOptionListOpt`
#[inline(always)]
fn r247<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(AnalyzeTableStmt {
        table_names: vec![p.get::<P<TableName>>(b + 3)?.into_inner()],
        no_write_to_bin_log: *p.peek::<bool>(b + 1)?,
        column_names: p.get::<Vec<CiStr>>(b + 5)?,
        column_choice: ColumnChoice::ColumnList,
        analyze_opts: p.get::<Vec<AnalyzeOpt>>(b + 6)?,
        ..Default::default()
    }))))
}

/// `AnalyzeTableStmt: analyze NoWriteToBinLogAliasOpt tableKwd TableName partition PartitionNameList columns IdentList AnalyzeOptionListOpt`
#[inline(always)]
fn r248<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(AnalyzeTableStmt {
        table_names: vec![p.get::<P<TableName>>(b + 3)?.into_inner()],
        no_write_to_bin_log: *p.peek::<bool>(b + 1)?,
        partition_names: p.get::<Vec<CiStr>>(b + 5)?,
        column_names: p.get::<Vec<CiStr>>(b + 7)?,
        column_choice: ColumnChoice::ColumnList,
        analyze_opts: p.get::<Vec<AnalyzeOpt>>(b + 8)?,
        ..Default::default()
    }))))
}

/// `AllColumnsOrPredicateColumnsOpt: `
#[inline(always)]
fn r249<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::ColumnChoice(ColumnChoice::DefaultChoice))
}

/// `AllColumnsOrPredicateColumnsOpt: all columns`
#[inline(always)]
fn r250<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::ColumnChoice(ColumnChoice::AllColumns))
}

/// `AllColumnsOrPredicateColumnsOpt: predicate columns`
#[inline(always)]
fn r251<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::ColumnChoice(ColumnChoice::PredicateColumns))
}

/// `AnalyzeOptionListOpt: `
#[inline(always)]
fn r252<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::AnalyzeOptList(Vec::new()))
}

/// `AnalyzeOptionListOpt: with AnalyzeOptionList`
#[inline(always)]
fn r253<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::AnalyzeOptList(p.get::<Vec<AnalyzeOpt>>(b + 1)?))
}

/// `AnalyzeOptionList: AnalyzeOption`
#[inline(always)]
fn r254<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::AnalyzeOptList(vec![p.get::<AnalyzeOpt>(b)?]))
}

/// `AnalyzeOptionList: AnalyzeOptionList ',' AnalyzeOption`
#[inline(always)]
fn r255<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::AnalyzeOptList(pushed(
        p.get::<Vec<AnalyzeOpt>>(b)?,
        p.get::<AnalyzeOpt>(b + 2)?,
    )))
}

/// `AnalyzeOptionList: AnalyzeOptionList AnalyzeOption`
#[inline(always)]
fn r256<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::AnalyzeOptList(pushed(
        p.get::<Vec<AnalyzeOpt>>(b)?,
        p.get::<AnalyzeOpt>(b + 1)?,
    )))
}

/// `AnalyzeOption: NUM buckets`
#[inline(always)]
fn r257<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut yy = Val::None;
    yy = Val::AnalyzeOpt(P::new(AnalyzeOpt {
        type_: AnalyzeOptionType::NumBuckets,
        value: Some({
            let v = p.take(b);
            value_expr_with(v, "", "")?
        }),
    }));
    Ok(yy)
}

/// `AnalyzeOption: NUM topn`
#[inline(always)]
fn r258<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut yy = Val::None;
    yy = Val::AnalyzeOpt(P::new(AnalyzeOpt {
        type_: AnalyzeOptionType::NumTopN,
        value: Some({
            let v = p.take(b);
            value_expr_with(v, "", "")?
        }),
    }));
    Ok(yy)
}

/// `AnalyzeOption: NUM cmSketch depth`
#[inline(always)]
fn r259<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut yy = Val::None;
    yy = Val::AnalyzeOpt(P::new(AnalyzeOpt {
        type_: AnalyzeOptionType::CMSketchDepth,
        value: Some({
            let v = p.take(b);
            value_expr_with(v, "", "")?
        }),
    }));
    Ok(yy)
}

/// `AnalyzeOption: NUM cmSketch width`
#[inline(always)]
fn r260<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut yy = Val::None;
    yy = Val::AnalyzeOpt(P::new(AnalyzeOpt {
        type_: AnalyzeOptionType::CMSketchWidth,
        value: Some({
            let v = p.take(b);
            value_expr_with(v, "", "")?
        }),
    }));
    Ok(yy)
}

/// `AnalyzeOption: NUM samples`
#[inline(always)]
fn r261<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut yy = Val::None;
    yy = Val::AnalyzeOpt(P::new(AnalyzeOpt {
        type_: AnalyzeOptionType::NumSamples,
        value: Some({
            let v = p.take(b);
            value_expr_with(v, "", "")?
        }),
    }));
    Ok(yy)
}

/// `AnalyzeOption: NumLiteral sampleRate`
#[inline(always)]
fn r262<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut yy = Val::None;
    yy = Val::AnalyzeOpt(P::new(AnalyzeOpt {
        type_: AnalyzeOptionType::SampleRate,
        value: Some({
            let v = p.take(b);
            value_expr_with(v, "", "")?
        }),
    }));
    Ok(yy)
}

/// `AnalyzeOption: NumLiteral ndvRate`
#[inline(always)]
fn r263<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut yy = Val::None;
    yy = Val::AnalyzeOpt(P::new(AnalyzeOpt {
        type_: AnalyzeOptionType::NDVRate,
        value: Some({
            let v = p.take(b);
            value_expr_with(v, "", "")?
        }),
    }));
    Ok(yy)
}

/// `AnalyzeOption: defaultKwd buckets`
#[inline(always)]
fn r264<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::AnalyzeOpt(P::new(AnalyzeOpt {
        type_: AnalyzeOptionType::NumBuckets,
        ..Default::default()
    })))
}

/// `AnalyzeOption: defaultKwd topn`
#[inline(always)]
fn r265<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::AnalyzeOpt(P::new(AnalyzeOpt {
        type_: AnalyzeOptionType::NumTopN,
        ..Default::default()
    })))
}

/// `AnalyzeOption: defaultKwd samples`
#[inline(always)]
fn r266<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::AnalyzeOpt(P::new(AnalyzeOpt {
        type_: AnalyzeOptionType::NumSamples,
        ..Default::default()
    })))
}

/// `AnalyzeOption: defaultKwd sampleRate`
#[inline(always)]
fn r267<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::AnalyzeOpt(P::new(AnalyzeOpt {
        type_: AnalyzeOptionType::SampleRate,
        ..Default::default()
    })))
}

/// `AnalyzeOption: defaultKwd ndvRate`
#[inline(always)]
fn r268<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::AnalyzeOpt(P::new(AnalyzeOpt {
        type_: AnalyzeOptionType::NDVRate,
        ..Default::default()
    })))
}

/// `Assignment: ColumnName EqOrAssignmentEq ExprOrDefault`
#[inline(always)]
fn r269<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Assignment(P::new(Assignment {
        column: p.get::<P<ColumnName>>(b)?,
        expr: p.get::<Expr>(b + 2)?,
    })))
}

/// `AssignmentList: Assignment`
#[inline(always)]
fn r270<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::AssignmentList(vec![
        p.get::<P<Assignment>>(b)?.into_inner(),
    ]))
}

/// `AssignmentList: AssignmentList ',' Assignment`
#[inline(always)]
fn r271<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::AssignmentList(pushed(
        p.get::<Vec<Assignment>>(b)?,
        p.get::<P<Assignment>>(b + 2)?.into_inner(),
    )))
}

/// `BeginTransactionStmt: begin WorkOpt`
#[inline(always)]
fn r272<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(BeginStmt::default()))))
}

/// `BeginTransactionStmt: begin pessimistic`
#[inline(always)]
fn r273<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(BeginStmt {
        mode: Str::from_static("PESSIMISTIC"),
        ..Default::default()
    }))))
}

/// `BeginTransactionStmt: begin optimistic`
#[inline(always)]
fn r274<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(BeginStmt {
        mode: Str::from_static("OPTIMISTIC"),
        ..Default::default()
    }))))
}

/// `BeginTransactionStmt: start transaction with consistent snapshot ',' read only`
#[inline(always)]
fn r278<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(BeginStmt {
        read_only: true,
        ..Default::default()
    }))))
}

/// `BeginTransactionStmt: start transaction with causal consistency only`
#[inline(always)]
fn r282<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(BeginStmt {
        causal_consistency_only: true,
        ..Default::default()
    }))))
}

/// `BeginTransactionStmt: start transaction read only AsOfClause`
#[inline(always)]
fn r284<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(BeginStmt {
        read_only: true,
        as_of: Some(p.get::<P<AsOfClause>>(b + 4)?),
        ..Default::default()
    }))))
}

/// `BinlogStmt: binlog stringLit`
#[inline(always)]
fn r285<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(BinlogStmt {
        str: p.ident(b + 1)?,
        ..Default::default()
    }))))
}

/// `ColumnDef: ColumnName Type ColumnOptionListOpt`
#[inline(always)]
fn r286<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut col_def = P::new(ColumnDef {
        name: p.get::<P<ColumnName>>(b)?,
        tp: Some(p.get::<P<FieldType>>(b + 1)?),
        options: p.get::<ColumnOptionList>(b + 2)?.options,
    });
    if let Err(err) = col_def.validate() {
        let e = err;
        p.append_error(e);
        return Err(Abort);
    }
    Ok(Val::ColumnDef(col_def))
}

/// `ColumnDef: ColumnName serial ColumnOptionListOpt`
#[inline(always)]
fn r287<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut tp = P::new(FieldType::new(mysql::TYPE_LONGLONG));
    let mut options = vec![
        ColumnOption {
            tp: ColumnOptionType::NotNull,
            ..Default::default()
        },
        ColumnOption {
            tp: ColumnOptionType::AutoIncrement,
            ..Default::default()
        },
        ColumnOption {
            tp: ColumnOptionType::UniqKey,
            ..Default::default()
        },
    ];
    options.extend(p.get::<ColumnOptionList>(b + 2)?.options);
    tp.add_flag(mysql::UNSIGNED_FLAG);
    let mut col_def = P::new(ColumnDef {
        name: p.get::<P<ColumnName>>(b)?,
        tp: Some(tp),
        options: options,
    });
    if let Err(err) = col_def.validate() {
        let e = err;
        p.append_error(e);
        return Err(Abort);
    }
    Ok(Val::ColumnDef(col_def))
}

/// `ColumnName: Identifier`
#[inline(always)]
fn r288<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::ColumnName(P::new(ColumnName {
        name: p.ci(b)?,
        ..Default::default()
    })))
}

/// `ColumnName: Identifier '.' Identifier`
#[inline(always)]
fn r289<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::ColumnName(P::new(ColumnName {
        table: p.ci(b)?,
        name: p.ci(b + 2)?,
        ..Default::default()
    })))
}

/// `ColumnName: Identifier '.' Identifier '.' Identifier`
#[inline(always)]
fn r290<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::ColumnName(P::new(ColumnName {
        schema: p.ci(b)?,
        table: p.ci(b + 2)?,
        name: p.ci(b + 4)?,
    })))
}

/// `ColumnNameList: ColumnName`
#[inline(always)]
fn r291<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::ColumnNameList(vec![
        p.get::<P<ColumnName>>(b)?.into_inner(),
    ]))
}

/// `ColumnNameList: ColumnNameList ',' ColumnName`
#[inline(always)]
fn r292<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::ColumnNameList(pushed(
        p.get::<Vec<ColumnName>>(b)?,
        p.get::<P<ColumnName>>(b + 2)?.into_inner(),
    )))
}

/// `ColumnNameListOpt: `
#[inline(always)]
fn r293<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::ColumnNameList(Vec::new()))
}

/// `IdentListWithParenOpt: `
#[inline(always)]
fn r295<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::CiStrList(Vec::new()))
}

/// `ColumnNameOrUserVarListOpt: `
#[inline(always)]
fn r299<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::ColumnNameOrUserVarList(Vec::new()))
}

/// `ColumnNameOrUserVariableList: ColumnNameOrUserVariable`
#[inline(always)]
fn r301<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::ColumnNameOrUserVarList(vec![
        p.get::<P<ColumnNameOrUserVar>>(b)?.into_inner(),
    ]))
}

/// `ColumnNameOrUserVariableList: ColumnNameOrUserVariableList ',' ColumnNameOrUserVariable`
#[inline(always)]
fn r302<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::ColumnNameOrUserVarList(pushed(
        p.get::<Vec<ColumnNameOrUserVar>>(b)?,
        p.get::<P<ColumnNameOrUserVar>>(b + 2)?.into_inner(),
    )))
}

/// `ColumnNameOrUserVariable: ColumnName`
#[inline(always)]
fn r303<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::ColumnNameOrUserVar(P::new(ColumnNameOrUserVar {
        column_name: Some(p.get::<P<ColumnName>>(b)?),
        ..Default::default()
    })))
}

/// `ColumnNameOrUserVariable: UserVariable`
#[inline(always)]
fn r304<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::ColumnNameOrUserVar(P::new(ColumnNameOrUserVar {
        user_var: Some(p.get::<P<VariableExpr>>(b)?),
        ..Default::default()
    })))
}

/// `ColumnNameOrUserVarListOptWithBrackets: '(' ColumnNameOrUserVarListOpt ')'`
#[inline(always)]
fn r306<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::ColumnNameOrUserVarList(
        p.get::<Vec<ColumnNameOrUserVar>>(b + 1)?,
    ))
}

/// `CommitStmt: commit WorkOpt`
#[inline(always)]
fn r307<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(CommitStmt::default()))))
}

/// `CommitStmt: commit WorkOpt CompletionTypeWithinTransaction`
#[inline(always)]
fn r308<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(CommitStmt {
        completion_type: *p.peek::<CompletionType>(b + 2)?,
        ..Default::default()
    }))))
}

/// `NotSym: not2`
#[inline(always)]
fn r316<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Ident("NOT".as_bytes()))
}

/// `EnforcedOrNotOrNotNullOpt: NotSym null`
#[inline(always)]
fn r321<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Int(0))
}

/// `EnforcedOrNotOrNotNullOpt: EnforcedOrNotOpt`
#[inline(always)]
fn r322<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut yy = Val::None;
    if *p.peek::<bool>(b)? {
        yy = Val::Int(1);
    } else {
        yy = Val::Int(2);
    }
    Ok(yy)
}

/// `ColumnOption: NotSym null`
#[inline(always)]
fn r323<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::ColumnOption(P::new(ColumnOption {
        tp: ColumnOptionType::NotNull,
        ..Default::default()
    })))
}

/// `ColumnOption: null`
#[inline(always)]
fn r324<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::ColumnOption(P::new(ColumnOption {
        tp: ColumnOptionType::Null,
        ..Default::default()
    })))
}

/// `ColumnOption: autoIncrement`
#[inline(always)]
fn r325<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::ColumnOption(P::new(ColumnOption {
        tp: ColumnOptionType::AutoIncrement,
        ..Default::default()
    })))
}

/// `ColumnOption: PrimaryOpt key GlobalOrLocalOpt`
#[inline(always)]
fn r326<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::ColumnOption(P::new(ColumnOption {
        tp: ColumnOptionType::PrimaryKey,
        str_value: p.ident(b + 2)?,
        ..Default::default()
    })))
}

/// `ColumnOption: PrimaryOpt key WithClustered GlobalOrLocalOpt`
#[inline(always)]
fn r327<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::ColumnOption(P::new(ColumnOption {
        tp: ColumnOptionType::PrimaryKey,
        primary_key_tp: *p.peek::<PrimaryKeyType>(b + 2)?,
        str_value: p.ident(b + 3)?,
        ..Default::default()
    })))
}

/// `ColumnOption: unique global`
#[inline(always)]
fn r328<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::ColumnOption(P::new(ColumnOption {
        tp: ColumnOptionType::UniqKey,
        str_value: Str::from_static("Global"),
        ..Default::default()
    })))
}

/// `ColumnOption: unique local`
#[inline(always)]
fn r329<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::ColumnOption(P::new(ColumnOption {
        tp: ColumnOptionType::UniqKey,
        ..Default::default()
    })))
}

/// `ColumnOption: unique key GlobalOrLocalOpt`
#[inline(always)]
fn r331<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::ColumnOption(P::new(ColumnOption {
        tp: ColumnOptionType::UniqKey,
        str_value: p.ident(b + 2)?,
        ..Default::default()
    })))
}

/// `ColumnOption: defaultKwd DefaultValueExpr`
#[inline(always)]
fn r332<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::ColumnOption(P::new(ColumnOption {
        tp: ColumnOptionType::DefaultValue,
        expr: Some(p.get::<Expr>(b + 1)?),
        ..Default::default()
    })))
}

/// `ColumnOption: serial defaultKwd value`
#[inline(always)]
fn r333<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::ColumnOptionList(P::new(ColumnOptionList {
        options: vec![
            ColumnOption {
                tp: ColumnOptionType::NotNull,
                ..Default::default()
            },
            ColumnOption {
                tp: ColumnOptionType::AutoIncrement,
                ..Default::default()
            },
            ColumnOption {
                tp: ColumnOptionType::UniqKey,
                ..Default::default()
            },
        ],
        ..Default::default()
    })))
}

/// `ColumnOption: on update NowSymOptionFraction`
#[inline(always)]
fn r334<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::ColumnOption(P::new(ColumnOption {
        tp: ColumnOptionType::OnUpdate,
        expr: Some(p.get::<Expr>(b + 2)?),
        ..Default::default()
    })))
}

/// `ColumnOption: comment stringLit`
#[inline(always)]
fn r335<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut yy = Val::None;
    yy = Val::ColumnOption(P::new(ColumnOption {
        tp: ColumnOptionType::Comment,
        expr: Some(Expr::from({
            let v = Val::Str(p.ident(b + 1)?);
            value_expr_with(v, "", "")?
        })),
        ..Default::default()
    }));
    Ok(yy)
}

/// `ColumnOption: ConstraintKeywordOpt check '(' Expression ')' EnforcedOrNotOrNotNullOpt`
#[inline(always)]
fn r336<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut yy = Val::None;
    let mut keep = true;
    let mut option_check = P::new(ColumnOption {
        tp: ColumnOptionType::Check,
        expr: Some(p.get::<Expr>(b + 3)?),
        enforced: true,
        ..Default::default()
    });
    if !p.is_nil(b) {
        option_check.constraint_name = p.get::<Str>(b)?;
    }
    {
        let tag = *p.peek::<i64>(b + 5)?;
        if tag == 0 {
            keep = false;
            yy = Val::ColumnOptionList(P::new(ColumnOptionList {
                options: vec![
                    option_check.into_inner(),
                    ColumnOption {
                        tp: ColumnOptionType::NotNull,
                        ..Default::default()
                    },
                ],
                ..Default::default()
            }));
        } else if tag == 1 {
            option_check.enforced = true;
            keep = false;
            yy = Val::ColumnOption(option_check);
        } else if tag == 2 {
            option_check.enforced = false;
            keep = false;
            yy = Val::ColumnOption(option_check);
        }
    }
    if keep {
        yy = p.take(b);
    }
    Ok(yy)
}

/// `ColumnOption: GeneratedAlways as '(' Expression ')' VirtualOrStored`
#[inline(always)]
fn r337<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut start_offset = p.start_offset(b + 3);
    let mut end_offset = p.end_offset(b + 4);
    let mut expr = p.get::<Expr>(b + 3)?;
    Ok(Val::ColumnOption(P::new(ColumnOption {
        tp: ColumnOptionType::Generated,
        expr: Some(expr),
        stored: *p.peek::<bool>(b + 5)?,
        ..Default::default()
    })))
}

/// `ColumnOption: ReferDef`
#[inline(always)]
fn r338<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::ColumnOption(P::new(ColumnOption {
        tp: ColumnOptionType::Reference,
        refer: Some(p.get::<P<ReferenceDef>>(b)?),
        ..Default::default()
    })))
}

/// `ColumnOption: collate CollationName`
#[inline(always)]
fn r339<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::ColumnOption(P::new(ColumnOption {
        tp: ColumnOptionType::Collate,
        str_value: p.ident(b + 1)?,
        ..Default::default()
    })))
}

/// `ColumnOption: columnFormat ColumnFormat`
#[inline(always)]
fn r340<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::ColumnOption(P::new(ColumnOption {
        tp: ColumnOptionType::ColumnFormat,
        str_value: p.ident(b + 1)?,
        ..Default::default()
    })))
}

/// `ColumnOption: storage StorageMedia`
#[inline(always)]
fn r341<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut yy = Val::None;
    yy = Val::ColumnOption(P::new(ColumnOption {
        tp: ColumnOptionType::Storage,
        str_value: p.ident(b + 1)?,
        ..Default::default()
    }));
    let e = p.errorf(
        "The STORAGE clause is parsed but ignored by all storage engines.",
        &[],
    );
    p.append_error(e);
    p.last_error_as_warn();
    Ok(yy)
}

/// `ColumnOption: autoRandom AutoRandomOpt`
#[inline(always)]
fn r342<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::ColumnOption(P::new(ColumnOption {
        tp: ColumnOptionType::AutoRandom,
        auto_rand_opt: p.get::<AutoRandomOption>(b + 1)?,
        ..Default::default()
    })))
}

/// `ColumnOption: secondaryEngineAttribute EqOpt stringLit`
#[inline(always)]
fn r343<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::ColumnOption(P::new(ColumnOption {
        tp: ColumnOptionType::SecondaryEngineAttribute,
        str_value: p.ident(b + 2)?,
        ..Default::default()
    })))
}

/// `ColumnOption: GeneratedAlways as row start`
#[inline(always)]
fn r344<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    if !p.options.enable_maria_db {
        let e = errs::ERR_SYNTAX.plain();
        p.append_error(e);
        return Err(Abort);
    }
    Ok(Val::ColumnOption(P::new(ColumnOption {
        tp: ColumnOptionType::MariaDBRowStart,
        ..Default::default()
    })))
}

/// `ColumnOption: GeneratedAlways as row end`
#[inline(always)]
fn r345<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    if !p.options.enable_maria_db {
        let e = errs::ERR_SYNTAX.plain();
        p.append_error(e);
        return Err(Abort);
    }
    Ok(Val::ColumnOption(P::new(ColumnOption {
        tp: ColumnOptionType::MariaDBRowEnd,
        ..Default::default()
    })))
}

/// `ColumnOption: srid NUM`
#[inline(always)]
fn r346<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut srid = get_uint64_from_num(p.raw(b + 1));
    if srid > 4294967295 {
        let e = errs::ERR_DATA_OUT_OF_RANGE.with(&[Arg::S(bytes("SRID")), Arg::S(bytes("SRID"))]);
        p.append_error(e);
        return Err(Abort);
    }
    Ok(Val::ColumnOption(P::new(ColumnOption {
        tp: ColumnOptionType::SRID,
        srid: (srid as u32),
        ..Default::default()
    })))
}

/// `ColumnOption: srid hexLit`
#[inline(always)]
fn r347<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    // Zeros before the number do not count.
    let v = p.get::<Value>(b + 1)?;
    let n = v
        .to_bytes()
        .iter()
        .skip_while(|b| **b == 0)
        .try_fold(0u32, |n, b| n.checked_mul(256).map(|n| n | u32::from(*b)));
    let Some(srid) = n else {
        p.append_error(errs::ERR_DATA_OUT_OF_RANGE.with(&[Arg::S(b"SRID"), Arg::S(b"SRID")]));
        return Err(Abort);
    };
    Ok(Val::ColumnOption(P::new(ColumnOption {
        tp: ColumnOptionType::SRID,
        srid,
        ..Default::default()
    })))
}

/// `AutoRandomOpt: `
#[inline(always)]
fn r348<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::AutoRandomOption(P::new(AutoRandomOption {
        shard_bits: -1,
        range_bits: -1,
    })))
}

/// `AutoRandomOpt: '(' LengthNum ')'`
#[inline(always)]
fn r349<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::AutoRandomOption(P::new(AutoRandomOption {
        shard_bits: ((*p.peek::<u64>(b + 1)?) as i64),
        range_bits: -1,
    })))
}

/// `AutoRandomOpt: '(' LengthNum ',' LengthNum ')'`
#[inline(always)]
fn r350<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::AutoRandomOption(P::new(AutoRandomOption {
        shard_bits: ((*p.peek::<u64>(b + 1)?) as i64),
        range_bits: ((*p.peek::<u64>(b + 3)?) as i64),
    })))
}

/// `ColumnFormat: defaultKwd`
#[inline(always)]
fn r354<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Ident("DEFAULT".as_bytes()))
}

/// `ColumnFormat: fixed`
#[inline(always)]
fn r355<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Ident("FIXED".as_bytes()))
}

/// `ColumnFormat: dynamic`
#[inline(always)]
fn r356<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Ident("DYNAMIC".as_bytes()))
}

/// `ColumnOptionList: ColumnOption`
#[inline(always)]
fn r362<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut yy = Val::None;
    if p.is::<P<ColumnOption>>(b) {
        let mut column_option = p.get::<P<ColumnOption>>(b)?;
        let mut has_collate_option = false;
        if column_option.tp == ColumnOptionType::Collate {
            has_collate_option = true;
        }
        yy = Val::ColumnOptionList(P::new(ColumnOptionList {
            has_collate_option: has_collate_option,
            options: vec![column_option.into_inner()],
        }));
    } else {
        yy = p.take(b);
    }
    Ok(yy)
}

/// `ColumnOptionList: ColumnOptionList ColumnOption`
#[inline(always)]
fn r363<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut column_option_list = p.get::<ColumnOptionList>(b)?;
    if p.is::<P<ColumnOption>>(b + 1) {
        let mut column_option = p.get::<P<ColumnOption>>(b + 1)?;
        if column_option.tp == ColumnOptionType::Collate && column_option_list.has_collate_option {
            let e = errs::ERR_PARSE.with(&[
                Arg::S(bytes("Multiple COLLATE clauses")),
                Arg::S(bytes(&p.errorf("", &[]).full())),
            ]);
            p.append_error(e);
            return Err(Abort);
        }
        column_option_list.options.push(column_option.into_inner());
    } else {
        if column_option_list.has_collate_option
            && p.peek::<ColumnOptionList>(b + 1)?.has_collate_option
        {
            let e = errs::ERR_PARSE.with(&[
                Arg::S(bytes("Multiple COLLATE clauses")),
                Arg::S(bytes(&p.errorf("", &[]).full())),
            ]);
            p.append_error(e);
            return Err(Abort);
        }
        column_option_list
            .options
            .extend(p.get::<ColumnOptionList>(b + 1)?.options);
    }
    Ok(Val::ColumnOptionList(P::new(column_option_list)))
}

/// `ColumnOptionListOpt: `
#[inline(always)]
fn r364<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::ColumnOptionList(P::new(ColumnOptionList::default())))
}

/// `ConstraintElem: primary key IndexNameAndTypeOpt '(' IndexPartSpecificationList ')' IndexOptionList`
#[inline(always)]
fn r366<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut c = P::new(Constraint {
        tp: ConstraintType::PrimaryKey,
        keys: p.get::<Vec<IndexPartSpecification>>(b + 4)?,
        name: nn!(P::<NullString>::peek(nn!(item(
            &p.peek::<Vec<Val>>(b + 2)?,
            0
        ))))
        .string
        .clone(),
        is_empty_index: nn!(P::<NullString>::peek(nn!(item(
            &p.peek::<Vec<Val>>(b + 2)?,
            0
        ))))
        .empty,
        ..Default::default()
    });
    if !p.is_nil(b + 6) {
        c.option = Some(p.get::<P<IndexOption>>(b + 6)?);
    }
    {
        let mut index_type = nn!(item(&p.peek::<Vec<Val>>(b + 2)?, 1)).clone();
        if !matches!(index_type, Val::None) {
            if c.option.is_none() {
                c.option = Some(P::new(IndexOption::default()));
            }
            nn!(c.option.as_mut()).tp = *nn!(IndexType::peek(&index_type));
        }
    }
    Ok(Val::Constraint(c))
}

/// `ConstraintElem: fulltext KeyOrIndexOpt IndexName '(' FullTextIndexPartSpecificationList ')' IndexOptionList`
#[inline(always)]
fn r367<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let parts = p.get::<Vec<FullTextIndexPartSpecification>>(b + 4)?;
    let name = p.get::<P<NullString>>(b + 2)?.into_inner();
    Ok(Val::Constraint(P::new(Constraint {
        tp: ConstraintType::Fulltext,
        keys: full_text_parts(&parts),
        full_text_index_part_specifications: parts,
        name: name.string,
        is_empty_index: name.empty,
        option: Some(p.get_opt(b + 6)?.unwrap_or_default()),
        ..Default::default()
    })))
}

/// `ConstraintElem: spatial KeyOrIndexOpt IndexName '(' IndexPartSpecificationList ')' IndexOptionList`
#[inline(always)]
fn r368<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut c = P::new(Constraint {
        tp: ConstraintType::Spatial,
        keys: p.get::<Vec<IndexPartSpecification>>(b + 4)?,
        name: p.peek::<P<NullString>>(b + 2)?.string.clone(),
        is_empty_index: p.peek::<P<NullString>>(b + 2)?.empty,
        ..Default::default()
    });
    if !p.is_nil(b + 6) {
        c.option = Some(p.get::<P<IndexOption>>(b + 6)?);
    } else {
        c.option = Some(P::new(IndexOption::default()));
    }
    Ok(Val::Constraint(c))
}

/// `ConstraintElem: KeyOrIndex IfNotExists IndexNameAndTypeOpt '(' IndexPartSpecificationList ')' IndexOptionList`
#[inline(always)]
fn r369<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut c = P::new(Constraint {
        if_not_exists: *p.peek::<bool>(b + 1)?,
        tp: ConstraintType::Index,
        keys: p.get::<Vec<IndexPartSpecification>>(b + 4)?,
        name: nn!(P::<NullString>::peek(nn!(item(
            &p.peek::<Vec<Val>>(b + 2)?,
            0
        ))))
        .string
        .clone(),
        is_empty_index: nn!(P::<NullString>::peek(nn!(item(
            &p.peek::<Vec<Val>>(b + 2)?,
            0
        ))))
        .empty,
        ..Default::default()
    });
    if !p.is_nil(b + 6) {
        c.option = Some(p.get::<P<IndexOption>>(b + 6)?);
    }
    {
        let mut index_type = nn!(item(&p.peek::<Vec<Val>>(b + 2)?, 1)).clone();
        if !matches!(index_type, Val::None) {
            if c.option.is_none() {
                c.option = Some(P::new(IndexOption::default()));
            }
            nn!(c.option.as_mut()).tp = *nn!(IndexType::peek(&index_type));
        }
    }
    Ok(Val::Constraint(c))
}

/// `ConstraintElem: unique KeyOrIndexOpt IndexNameAndTypeOpt '(' IndexPartSpecificationList ')' IndexOptionList`
#[inline(always)]
fn r370<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut c = P::new(Constraint {
        tp: ConstraintType::Uniq,
        keys: p.get::<Vec<IndexPartSpecification>>(b + 4)?,
        name: nn!(P::<NullString>::peek(nn!(item(
            &p.peek::<Vec<Val>>(b + 2)?,
            0
        ))))
        .string
        .clone(),
        is_empty_index: nn!(P::<NullString>::peek(nn!(item(
            &p.peek::<Vec<Val>>(b + 2)?,
            0
        ))))
        .empty,
        ..Default::default()
    });
    if !p.is_nil(b + 6) {
        c.option = Some(p.get::<P<IndexOption>>(b + 6)?);
    }
    {
        let mut index_type = nn!(item(&p.peek::<Vec<Val>>(b + 2)?, 1)).clone();
        if !matches!(index_type, Val::None) {
            if c.option.is_none() {
                c.option = Some(P::new(IndexOption::default()));
            }
            nn!(c.option.as_mut()).tp = *nn!(IndexType::peek(&index_type));
        }
    }
    Ok(Val::Constraint(c))
}

/// `ConstraintElem: foreign key IfNotExists IndexName '(' IndexPartSpecificationList ')' ReferDef`
#[inline(always)]
fn r371<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Constraint(P::new(Constraint {
        if_not_exists: *p.peek::<bool>(b + 2)?,
        tp: ConstraintType::ForeignKey,
        keys: p.get::<Vec<IndexPartSpecification>>(b + 5)?,
        name: p.peek::<P<NullString>>(b + 3)?.string.clone(),
        refer: Some(p.get::<P<ReferenceDef>>(b + 7)?),
        is_empty_index: p.peek::<P<NullString>>(b + 3)?.empty,
        ..Default::default()
    })))
}

/// `ConstraintElem: check '(' Expression ')' EnforcedOrNotOpt`
#[inline(always)]
fn r372<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Constraint(P::new(Constraint {
        tp: ConstraintType::Check,
        expr: Some(p.get::<Expr>(b + 2)?),
        enforced: *p.peek::<bool>(b + 4)?,
        ..Default::default()
    })))
}

/// `Match: match full`
#[inline(always)]
fn r373<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::MatchType(MatchType::Full))
}

/// `Match: match partial`
#[inline(always)]
fn r374<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::MatchType(MatchType::Partial))
}

/// `Match: match simple`
#[inline(always)]
fn r375<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::MatchType(MatchType::Simple))
}

/// `MatchOpt: `
#[inline(always)]
fn r376<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::MatchType(MatchType::None))
}

/// `MatchOpt: Match`
#[inline(always)]
fn r377<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut yy = Val::None;
    yy = p.take(b);
    let e = p.errorf(
        "The MATCH clause is parsed but ignored by all storage engines.",
        &[],
    );
    p.append_error(e);
    p.last_error_as_warn();
    Ok(yy)
}

/// `ReferDef: references TableName IndexPartSpecificationListOpt MatchOpt OnDeleteUpdateOpt`
#[inline(always)]
fn r378<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut on_delete_update = p.get::<Vec<Val>>(b + 4)?;
    Ok(Val::ReferenceDef(P::new(ReferenceDef {
        table: p.get::<P<TableName>>(b + 1)?,
        index_part_specifications: p.get::<Vec<IndexPartSpecification>>(b + 2)?,
        on_delete: nn!(P::<OnDeleteOpt>::peek(nn!(item(&on_delete_update, 0)))).clone(),
        on_update: nn!(P::<OnUpdateOpt>::peek(nn!(item(&on_delete_update, 1)))).clone(),
        match_: *p.peek::<MatchType>(b + 3)?,
    })))
}

/// `OnDelete: on deleteKwd ReferOpt`
#[inline(always)]
fn r379<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::OnDeleteOpt(P::new(OnDeleteOpt {
        refer_opt: *p.peek::<ReferOptionType>(b + 2)?,
    })))
}

/// `OnUpdate: on update ReferOpt`
#[inline(always)]
fn r380<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::OnUpdateOpt(P::new(OnUpdateOpt {
        refer_opt: *p.peek::<ReferOptionType>(b + 2)?,
    })))
}

/// `OnDeleteUpdateOpt: `
#[inline(always)]
fn r381<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Any(vec![
        Val::OnDeleteOpt(P::new(OnDeleteOpt::default())),
        Val::OnUpdateOpt(P::new(OnUpdateOpt::default())),
    ]))
}

/// `OnDeleteUpdateOpt: OnDelete`
#[inline(always)]
fn r382<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Any(vec![
        p.take(b),
        Val::OnUpdateOpt(P::new(OnUpdateOpt::default())),
    ]))
}

/// `OnDeleteUpdateOpt: OnUpdate`
#[inline(always)]
fn r383<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Any(vec![
        Val::OnDeleteOpt(P::new(OnDeleteOpt::default())),
        p.take(b),
    ]))
}

/// `OnDeleteUpdateOpt: OnDelete OnUpdate`
#[inline(always)]
fn r384<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Any(vec![p.take(b), p.take(b + 1)]))
}

/// `OnDeleteUpdateOpt: OnUpdate OnDelete`
#[inline(always)]
fn r385<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Any(vec![p.take(b + 1), p.take(b)]))
}

/// `ReferOpt: restrict`
#[inline(always)]
fn r386<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::ReferOptionType(ReferOptionType::Restrict))
}

/// `ReferOpt: cascade`
#[inline(always)]
fn r387<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::ReferOptionType(ReferOptionType::Cascade))
}

/// `ReferOpt: set null`
#[inline(always)]
fn r388<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::ReferOptionType(ReferOptionType::SetNull))
}

/// `ReferOpt: no action`
#[inline(always)]
fn r389<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::ReferOptionType(ReferOptionType::NoAction))
}

/// `ReferOpt: set defaultKwd`
#[inline(always)]
fn r390<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut yy = Val::None;
    yy = Val::ReferOptionType(ReferOptionType::SetDefault);
    let e = p.errorf(
        "The SET DEFAULT clause is parsed but ignored by all storage engines.",
        &[],
    );
    p.append_error(e);
    p.last_error_as_warn();
    Ok(yy)
}

/// `DefaultValueExpr: '(' Identifier ')'`
#[inline(always)]
fn r395<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Expr(Expr::from(P::new(ColumnNameExpr {
        name: P::new(ColumnName {
            name: p.ci(b + 1)?,
            ..Default::default()
        }),
        pos: 0,
    }))))
}

/// `BuiltinFunction: '(' BuiltinFunction ')'`
#[inline(always)]
fn r397<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Expr(Expr::from(p.get::<P<FuncCallExpr>>(b + 1)?)))
}

/// `BuiltinFunction: identifier '(' ')'`
#[inline(always)]
fn r398<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Expr(Expr::from(P::new(FuncCallExpr {
        fn_name: p.ci(b)?,
        ..Default::default()
    }))))
}

/// `BuiltinFunction: identifier '(' ExpressionList ')'`
#[inline(always)]
fn r399<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Expr(Expr::from(P::new(FuncCallExpr {
        fn_name: p.ci(b)?,
        args: p.get::<Vec<Expr>>(b + 2)?,
        ..Default::default()
    }))))
}

/// `NowSymOptionFraction: NowSym`
#[inline(always)]
fn r416<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Expr(Expr::from(P::new(FuncCallExpr {
        fn_name: CiStr::from_static("CURRENT_TIMESTAMP"),
        ..Default::default()
    }))))
}

/// `NowSymOptionFraction: NowSymFunc '(' NUM ')'`
#[inline(always)]
fn r418<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut yy = Val::None;
    yy = Val::Expr(Expr::from(P::new(FuncCallExpr {
        fn_name: CiStr::from_static("CURRENT_TIMESTAMP"),
        args: vec![Expr::from({
            let v = p.take(b + 2);
            p.value_expr(v)?
        })],
        ..Default::default()
    })));
    Ok(yy)
}

/// `NowSymOptionFraction: CurdateSym '(' ')'`
#[inline(always)]
fn r419<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Expr(Expr::from(P::new(FuncCallExpr {
        fn_name: CiStr::from_static("CURRENT_DATE"),
        ..Default::default()
    }))))
}

/// `NextValueForSequence: next value forKwd TableName`
#[inline(always)]
fn r423<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut obj_name_expr = P::new(TableNameExpr {
        name: p.get::<P<TableName>>(b + 3)?,
        pos: 0,
    });
    Ok(Val::Expr(Expr::from(P::new(FuncCallExpr {
        fn_name: CiStr::from_static("nextval"),
        args: vec![Expr::from(obj_name_expr)],
        ..Default::default()
    }))))
}

/// `NextValueForSequence: nextval '(' TableName ')'`
#[inline(always)]
fn r424<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut obj_name_expr = P::new(TableNameExpr {
        name: p.get::<P<TableName>>(b + 2)?,
        pos: 0,
    });
    Ok(Val::Expr(Expr::from(P::new(FuncCallExpr {
        fn_name: CiStr::from_static("nextval"),
        args: vec![Expr::from(obj_name_expr)],
        ..Default::default()
    }))))
}

/// `SignedLiteral: Literal`
#[inline(always)]
fn r434<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut yy = Val::None;
    yy = Val::Expr(Expr::from({
        let v = Val::Expr(p.get::<Expr>(b)?);
        p.value_expr(v)?
    }));
    Ok(yy)
}

/// `SignedLiteral: '+' NumLiteral`
#[inline(always)]
fn r435<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut yy = Val::None;
    yy = Val::Expr(Expr::from(P::new(UnaryOperationExpr {
        op: Op::Plus,
        v: Expr::from({
            let v = p.take(b + 1);
            p.value_expr(v)?
        }),
        pos: 0,
    })));
    Ok(yy)
}

/// `SignedLiteral: '-' NumLiteral`
#[inline(always)]
fn r436<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut yy = Val::None;
    yy = Val::Expr(Expr::from(P::new(UnaryOperationExpr {
        op: Op::Minus,
        v: Expr::from({
            let v = p.take(b + 1);
            p.value_expr(v)?
        }),
        pos: 0,
    })));
    Ok(yy)
}

/// `StatsType: cardinality`
#[inline(always)]
fn r440<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Byte(0))
}

/// `StatsType: dependency`
#[inline(always)]
fn r441<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Byte(1))
}

/// `StatsType: correlation`
#[inline(always)]
fn r442<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Byte(2))
}

/// `BindingStatusType: enabled`
#[inline(always)]
fn r443<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::BindingStatusType(BindingStatusType::Enabled))
}

/// `BindingStatusType: disabled`
#[inline(always)]
fn r444<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::BindingStatusType(BindingStatusType::Disabled))
}

/// `CreateStatisticsStmt: create statistics IfNotExists Identifier '(' StatsType ')' on TableName '(' ColumnNameList ')'`
#[inline(always)]
fn r445<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(CreateStatisticsStmt {
        if_not_exists: *p.peek::<bool>(b + 2)?,
        stats_name: p.ident(b + 3)?,
        stats_type: *p.peek::<u8>(b + 5)?,
        table: p.get::<P<TableName>>(b + 8)?,
        columns: p.get::<Vec<ColumnName>>(b + 10)?,
        text: Text::default(),
    }))))
}

/// `DropStatisticsStmt: drop statistics Identifier`
#[inline(always)]
fn r446<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(DropStatisticsStmt {
        stats_name: p.ident(b + 2)?,
        ..Default::default()
    }))))
}

/// `CreateIndexStmt: create IndexKeyTypeOpt index IfNotExists Identifier IndexTypeOpt on TableName '(' IndexPartSpecificationList ')' IndexOptionList IndexLockAndAlgorithmOpt`
#[inline(always)]
fn r447<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut index_option: Option<P<IndexOption>> = Default::default();
    if !p.is_nil(b + 11) {
        index_option = Some(p.get::<P<IndexOption>>(b + 11)?);
        if nn!(index_option.as_ref()).tp == IndexType::Invalid {
            if !p.is_nil(b + 5) {
                nn!(index_option.as_mut()).tp = *p.peek::<IndexType>(b + 5)?;
            }
        }
    } else {
        index_option = Some(P::new(IndexOption::default()));
        if !p.is_nil(b + 5) {
            nn!(index_option.as_mut()).tp = *p.peek::<IndexType>(b + 5)?;
        }
    }
    let mut index_lock_and_algorithm: Option<P<IndexLockAndAlgorithm>> = Default::default();
    if !p.is_nil(b + 12) {
        index_lock_and_algorithm = Some(p.get::<P<IndexLockAndAlgorithm>>(b + 12)?);
        if nn!(index_lock_and_algorithm.as_ref()).lock_tp == LockType::Default
            && nn!(index_lock_and_algorithm.as_ref()).algorithm_tp == AlgorithmType::Default
        {
            index_lock_and_algorithm = None;
        }
    }
    Ok(Val::Stmt(Stmt::from(P::new(CreateIndexStmt {
        if_not_exists: *p.peek::<bool>(b + 3)?,
        index_name: p.ident(b + 4)?,
        table: p.get::<P<TableName>>(b + 7)?,
        index_part_specifications: p.get::<Vec<IndexPartSpecification>>(b + 9)?,
        index_option: index_option,
        key_type: *p.peek::<IndexKeyType>(b + 1)?,
        lock_alg: index_lock_and_algorithm,
        full_text_index_part_specifications: Default::default(),
        text: Text::default(),
    }))))
}

/// `CreateIndexStmt: create fulltext index IfNotExists Identifier IndexTypeOpt on TableName '(' FullTextIndexPartSpecificationList ')' IndexOptionList IndexLockAndAlgorithmOpt`
#[inline(always)]
fn r448<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let parts = p.get::<Vec<FullTextIndexPartSpecification>>(b + 9)?;
    let mut option = p.get_opt::<P<IndexOption>>(b + 11)?.unwrap_or_default();
    if let Some(tp) = p.get_opt::<IndexType>(b + 5)?
        && option.tp == IndexType::Invalid
    {
        option.tp = tp;
    }
    let lock = p.get_opt::<P<IndexLockAndAlgorithm>>(b + 12)?;
    Ok(Val::Stmt(Stmt::from(P::new(CreateIndexStmt {
        if_not_exists: p.get(b + 3)?,
        index_name: p.ident(b + 4)?,
        table: p.get(b + 7)?,
        index_part_specifications: full_text_parts(&parts),
        full_text_index_part_specifications: parts,
        index_option: Some(option),
        key_type: IndexKeyType::Fulltext,
        lock_alg: lock
            .filter(|l| l.lock_tp != LockType::Default || l.algorithm_tp != AlgorithmType::Default),
        text: Text::default(),
    }))))
}

/// `IndexPartSpecificationListOpt: `
#[inline(always)]
fn r449<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::IndexPartSpecificationList(Vec::new()))
}

/// `IndexPartSpecificationList: IndexPartSpecification`
#[inline(always)]
fn r451<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::IndexPartSpecificationList(vec![
        p.get::<P<IndexPartSpecification>>(b)?.into_inner(),
    ]))
}

/// `IndexPartSpecificationList: IndexPartSpecificationList ',' IndexPartSpecification`
#[inline(always)]
fn r452<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::IndexPartSpecificationList(pushed(
        p.get::<Vec<IndexPartSpecification>>(b)?,
        p.get::<P<IndexPartSpecification>>(b + 2)?.into_inner(),
    )))
}

/// `IndexPartSpecification: ColumnName OptFieldLen OptOrder`
#[inline(always)]
fn r453<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::IndexPartSpecification(P::new(
        IndexPartSpecification {
            column: Some(p.get::<P<ColumnName>>(b)?),
            length: *p.peek::<i64>(b + 1)?,
            desc: *p.peek::<bool>(b + 2)?,
            ..Default::default()
        },
    )))
}

/// `IndexPartSpecification: '(' Expression ')' OptOrder`
#[inline(always)]
fn r454<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::IndexPartSpecification(P::new(
        IndexPartSpecification {
            expr: Some(p.get::<Expr>(b + 1)?),
            desc: *p.peek::<bool>(b + 3)?,
            ..Default::default()
        },
    )))
}

/// `FullTextIndexPartSpecificationList: FullTextIndexPartSpecification`
#[inline(always)]
fn r455<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::FullTextIndexPartSpecificationList(vec![
        p.get::<P<FullTextIndexPartSpecification>>(b)?.into_inner(),
    ]))
}

/// `FullTextIndexPartSpecificationList: FullTextIndexPartSpecificationList ',' FullTextIndexPartSpecification`
#[inline(always)]
fn r456<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::FullTextIndexPartSpecificationList(pushed(
        p.get::<Vec<FullTextIndexPartSpecification>>(b)?,
        p.get::<P<FullTextIndexPartSpecification>>(b + 2)?
            .into_inner(),
    )))
}

/// `FullTextIndexPartSpecification: ColumnName FullTextParserSpecListOpt`
#[inline(always)]
fn r457<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::FullTextIndexPartSpecification(P::new(
        FullTextIndexPartSpecification {
            column: p.get::<P<ColumnName>>(b)?,
            parser_specs: p.get::<Vec<FullTextParserSpec>>(b + 1)?,
        },
    )))
}

/// `FullTextParserSpecListOpt: `
#[inline(always)]
fn r458<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::FullTextParserSpecList(Vec::new()))
}

/// `FullTextParserSpecList: FullTextParserSpec`
#[inline(always)]
fn r460<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::FullTextParserSpecList(vec![
        p.get::<P<FullTextParserSpec>>(b)?.into_inner(),
    ]))
}

/// `FullTextParserSpecList: FullTextParserSpecList ',' FullTextParserSpec`
#[inline(always)]
fn r461<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::FullTextParserSpecList(pushed(
        p.get::<Vec<FullTextParserSpec>>(b)?,
        p.get::<P<FullTextParserSpec>>(b + 2)?.into_inner(),
    )))
}

/// `IndexLockAndAlgorithmOpt: LockClause`
#[inline(always)]
fn r463<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::IndexLockAndAlgorithm(P::new(IndexLockAndAlgorithm {
        lock_tp: *p.peek::<LockType>(b)?,
        algorithm_tp: AlgorithmType::Default,
    })))
}

/// `IndexLockAndAlgorithmOpt: AlgorithmClause`
#[inline(always)]
fn r464<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::IndexLockAndAlgorithm(P::new(IndexLockAndAlgorithm {
        lock_tp: LockType::Default,
        algorithm_tp: *p.peek::<AlgorithmType>(b)?,
    })))
}

/// `IndexLockAndAlgorithmOpt: LockClause AlgorithmClause`
#[inline(always)]
fn r465<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::IndexLockAndAlgorithm(P::new(IndexLockAndAlgorithm {
        lock_tp: *p.peek::<LockType>(b)?,
        algorithm_tp: *p.peek::<AlgorithmType>(b + 1)?,
    })))
}

/// `IndexLockAndAlgorithmOpt: AlgorithmClause LockClause`
#[inline(always)]
fn r466<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::IndexLockAndAlgorithm(P::new(IndexLockAndAlgorithm {
        lock_tp: *p.peek::<LockType>(b + 1)?,
        algorithm_tp: *p.peek::<AlgorithmType>(b)?,
    })))
}

/// `IndexKeyTypeOpt: `
#[inline(always)]
fn r467<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::IndexKeyType(IndexKeyType::None))
}

/// `IndexKeyTypeOpt: unique`
#[inline(always)]
fn r468<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::IndexKeyType(IndexKeyType::Unique))
}

/// `IndexKeyTypeOpt: spatial`
#[inline(always)]
fn r469<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::IndexKeyType(IndexKeyType::Spatial))
}

/// `IndexKeyTypeOpt: vectorType`
#[inline(always)]
fn r470<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::IndexKeyType(IndexKeyType::Vector))
}

/// `IndexKeyTypeOpt: columnar`
#[inline(always)]
fn r471<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::IndexKeyType(IndexKeyType::Columnar))
}

/// `AlterDatabaseStmt: alter DatabaseSym DBName AlterDatabaseOptionList`
#[inline(always)]
fn r472<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(AlterDatabaseStmt {
        name: p.ci(b + 2)?,
        alter_default_database: false,
        options: p.get::<Vec<DatabaseOption>>(b + 3)?,
        ..Default::default()
    }))))
}

/// `AlterDatabaseStmt: alter DatabaseSym AlterDatabaseOptionList`
#[inline(always)]
fn r473<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(AlterDatabaseStmt {
        name: CiStr::from_static(""),
        alter_default_database: true,
        options: p.get::<Vec<DatabaseOption>>(b + 2)?,
        ..Default::default()
    }))))
}

/// `AlterDatabaseOptionList: read only EqOpt DatabaseReadOnlyOpt`
#[inline(always)]
fn r475<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::DatabaseOptionList(vec![DatabaseOption {
        tp: DatabaseOptionType::ReadOnly,
        value: p.get::<Str>(b + 3)?,
        ..Default::default()
    }]))
}

/// `DatabaseReadOnlyOpt: defaultKwd`
#[inline(always)]
fn r476<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Str(Str::from_static("DEFAULT")))
}

/// `DatabaseReadOnlyOpt: NUM`
#[inline(always)]
fn r477<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut yy = Val::None;
    {
        let tag = get_uint64_from_num(p.raw(b));
        if tag == 0 {
            yy = Val::Str(Str::from_static("0"));
        } else if tag == 1 {
            yy = Val::Str(Str::from_static("1"));
        } else {
            let e = errs::ERR_SYNTAX.plain();
            p.append_error(e);
            return Err(Abort);
        }
    }
    Ok(yy)
}

/// `CreateDatabaseStmt: create DatabaseSym IfNotExists DBName DatabaseOptionListOpt`
#[inline(always)]
fn r478<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(CreateDatabaseStmt {
        if_not_exists: *p.peek::<bool>(b + 2)?,
        name: p.ci(b + 3)?,
        options: p.get::<Vec<DatabaseOption>>(b + 4)?,
        ..Default::default()
    }))))
}

/// `DatabaseOption: DefaultKwdOpt CharsetKw EqOpt CharsetName`
#[inline(always)]
fn r483<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::DatabaseOption(P::new(DatabaseOption {
        tp: DatabaseOptionType::Charset,
        value: p.ident(b + 3)?,
        ..Default::default()
    })))
}

/// `DatabaseOption: DefaultKwdOpt collate EqOpt CollationName`
#[inline(always)]
fn r484<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::DatabaseOption(P::new(DatabaseOption {
        tp: DatabaseOptionType::Collate,
        value: p.ident(b + 3)?,
        ..Default::default()
    })))
}

/// `DatabaseOption: DefaultKwdOpt encryption EqOpt EncryptionOpt`
#[inline(always)]
fn r485<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::DatabaseOption(P::new(DatabaseOption {
        tp: DatabaseOptionType::Encryption,
        value: p.ident(b + 3)?,
        ..Default::default()
    })))
}

/// `DatabaseOption: DefaultKwdOpt PlacementPolicyOption`
#[inline(always)]
fn r486<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut placement_options = p.get::<P<PlacementOption>>(b + 1)?;
    Ok(Val::DatabaseOption(P::new(DatabaseOption {
        tp: DatabaseOptionType::from_number((placement_options.tp) as i64),
        value: placement_options.str_value.clone(),
        uint_value: placement_options.uint_value,
        ..Default::default()
    })))
}

/// `DatabaseOption: PlacementPolicyOption`
#[inline(always)]
fn r487<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut placement_options = p.get::<P<PlacementOption>>(b)?;
    Ok(Val::DatabaseOption(P::new(DatabaseOption {
        tp: DatabaseOptionType::from_number((placement_options.tp) as i64),
        value: placement_options.str_value.clone(),
        uint_value: placement_options.uint_value,
        ..Default::default()
    })))
}

/// `DatabaseOption: set tiFlash replica LengthNum LocationLabelList`
#[inline(always)]
fn r488<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut tiflash_replica_spec = P::new(TiFlashReplicaSpec {
        count: *p.peek::<u64>(b + 3)?,
        labels: p.get::<Vec<Str>>(b + 4)?,
        ..Default::default()
    });
    Ok(Val::DatabaseOption(P::new(DatabaseOption {
        tp: DatabaseOptionType::SetTiFlashReplica,
        ti_flash_replica: Some(tiflash_replica_spec),
        ..Default::default()
    })))
}

/// `DatabaseOptionListOpt: `
#[inline(always)]
fn r489<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::DatabaseOptionList(Vec::new()))
}

/// `DatabaseOptionList: DatabaseOption`
#[inline(always)]
fn r491<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::DatabaseOptionList(vec![
        p.get::<P<DatabaseOption>>(b)?.into_inner(),
    ]))
}

/// `DatabaseOptionList: DatabaseOptionList DatabaseOption`
#[inline(always)]
fn r492<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::DatabaseOptionList(pushed(
        p.get::<Vec<DatabaseOption>>(b)?,
        p.get::<P<DatabaseOption>>(b + 1)?.into_inner(),
    )))
}

/// `CreateTableStmt: create OptTemporary tableKwd IfNotExists TableName TableElementListOpt CreateTableOptionListOpt PartitionOpt SplitIndexListOpt DuplicateOpt AsOpt CreateTableSelectOpt OnCommitOpt`
#[inline(always)]
fn r493<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut stmt = p.get::<P<CreateTableStmt>>(b + 5)?;
    stmt.table = Some(p.get::<P<TableName>>(b + 4)?);
    stmt.if_not_exists = *p.peek::<bool>(b + 3)?;
    stmt.temporary_keyword = *p.peek::<TemporaryKeyword>(b + 1)?;
    stmt.options = p.get::<Vec<TableOption>>(b + 6)?;
    if !p.is_nil(b + 7) {
        stmt.partition = Some(p.get::<P<PartitionOptions>>(b + 7)?);
    }
    if !p.is_nil(b + 8) {
        stmt.split_index = p.get::<Vec<SplitIndexOption>>(b + 8)?;
    }
    stmt.on_duplicate = *p.peek::<OnDuplicateKeyHandlingType>(b + 9)?;
    stmt.select = p.get::<P<CreateTableStmt>>(b + 11)?.into_inner().select;
    if (!p.is_nil(b + 12) && stmt.temporary_keyword != TemporaryKeyword::Global)
        || (stmt.temporary_keyword == TemporaryKeyword::Global && p.is_nil(b + 12))
    {
        let e = p.errorf(
            "GLOBAL TEMPORARY and ON COMMIT DELETE ROWS must appear together",
            &[],
        );
        p.append_error(e);
    } else {
        if stmt.temporary_keyword == TemporaryKeyword::Global {
            stmt.on_commit_delete = *p.peek::<bool>(b + 12)?;
        }
    }
    Ok(Val::Stmt(Stmt::from(stmt)))
}

/// `CreateTableStmt: create OptTemporary tableKwd IfNotExists TableName LikeTableWithOrWithoutParen OnCommitOpt`
#[inline(always)]
fn r494<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut tmp = P::new(CreateTableStmt {
        table: Some(p.get::<P<TableName>>(b + 4)?),
        refer_table: Some(p.get::<P<TableName>>(b + 5)?),
        if_not_exists: *p.peek::<bool>(b + 3)?,
        temporary_keyword: *p.peek::<TemporaryKeyword>(b + 1)?,
        ..Default::default()
    });
    if (!p.is_nil(b + 6) && tmp.temporary_keyword != TemporaryKeyword::Global)
        || (tmp.temporary_keyword == TemporaryKeyword::Global && p.is_nil(b + 6))
    {
        let e = p.errorf(
            "GLOBAL TEMPORARY and ON COMMIT DELETE ROWS must appear together",
            &[],
        );
        p.append_error(e);
    } else {
        if tmp.temporary_keyword == TemporaryKeyword::Global {
            tmp.on_commit_delete = *p.peek::<bool>(b + 6)?;
        }
    }
    Ok(Val::Stmt(Stmt::from(tmp)))
}

/// `PartitionOpt: partition by PartitionMethod PartitionNumOpt SubPartitionOpt PartitionDefinitionListOpt UpdateIndexesOpt`
#[inline(always)]
fn r501<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut method = p.get::<P<PartitionMethod>>(b + 2)?;
    method.num = *p.peek::<u64>(b + 3)?;
    let mut sub = p.get_opt::<P<PartitionMethod>>(b + 4)?;
    let mut defs = p
        .get_opt::<Vec<PartitionDefinition>>(b + 5)?
        .unwrap_or_default();
    let mut update_indexes = p.get_opt::<Vec<Constraint>>(b + 6)?.unwrap_or_default();
    let mut opt = P::new(PartitionOptions {
        partition_method: method.into_inner(),
        sub: sub,
        definitions: defs,
        update_indexes: update_indexes,
    });
    if let Err(err) = opt.validate() {
        let e = err;
        p.append_error(e);
        return Err(Abort);
    }
    Ok(Val::PartitionOptions(opt))
}

/// `UpdateIndexElem: Identifier GlobalOrLocal`
#[inline(always)]
fn r504<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut opt = P::new(IndexOption {
        global: *p.peek::<bool>(b + 1)?,
        ..Default::default()
    });
    Ok(Val::Constraint(P::new(Constraint {
        name: p.ident(b)?,
        option: Some(opt),
        ..Default::default()
    })))
}

/// `UpdateIndexesList: UpdateIndexElem`
#[inline(always)]
fn r505<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::ConstraintList(vec![
        p.get::<P<Constraint>>(b)?.into_inner(),
    ]))
}

/// `UpdateIndexesList: UpdateIndexesList ',' UpdateIndexElem`
#[inline(always)]
fn r506<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::ConstraintList(pushed(
        p.get::<Vec<Constraint>>(b)?,
        p.get::<P<Constraint>>(b + 2)?.into_inner(),
    )))
}

/// `UpdateIndexesOpt: update indexes '(' UpdateIndexesList ')'`
#[inline(always)]
fn r508<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(p.take(b + 3))
}

/// `SubPartitionMethod: LinearOpt key PartitionKeyAlgorithmOpt '(' ColumnNameListOpt ')'`
#[inline(always)]
fn r509<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut key_algorithm = p.get_opt::<P<PartitionKeyAlgorithm>>(b + 2)?;
    Ok(Val::PartitionMethod(P::new(PartitionMethod {
        tp: PartitionType::Key,
        linear: p.ident_ref(b)?.len() != 0,
        column_names: p.get::<Vec<ColumnName>>(b + 4)?,
        key_algorithm: key_algorithm,
        ..Default::default()
    })))
}

/// `SubPartitionMethod: LinearOpt hash '(' BitExpr ')'`
#[inline(always)]
fn r510<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::PartitionMethod(P::new(PartitionMethod {
        tp: PartitionType::Hash,
        linear: p.ident_ref(b)?.len() != 0,
        expr: Some(p.get::<Expr>(b + 3)?),
        ..Default::default()
    })))
}

/// `PartitionKeyAlgorithmOpt: algorithm eq NUM`
#[inline(always)]
fn r512<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut tp = get_uint64_from_num(p.raw(b + 2));
    if tp != 1 && tp != 2 {
        let e = errs::ERR_SYNTAX.plain();
        p.append_error(e);
        return Err(Abort);
    }
    Ok(Val::PartitionKeyAlgorithm(P::new(PartitionKeyAlgorithm {
        type_: tp,
    })))
}

/// `PartitionMethod: rangeKwd '(' BitExpr ')' PartitionIntervalOpt`
#[inline(always)]
fn r514<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut partition_interval = p.get_opt::<P<PartitionInterval>>(b + 4)?;
    Ok(Val::PartitionMethod(P::new(PartitionMethod {
        tp: PartitionType::Range,
        expr: Some(p.get::<Expr>(b + 2)?),
        interval: partition_interval,
        ..Default::default()
    })))
}

/// `PartitionMethod: rangeKwd FieldsOrColumns '(' ColumnNameList ')' PartitionIntervalOpt`
#[inline(always)]
fn r515<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut partition_interval = p.get_opt::<P<PartitionInterval>>(b + 5)?;
    Ok(Val::PartitionMethod(P::new(PartitionMethod {
        tp: PartitionType::Range,
        column_names: p.get::<Vec<ColumnName>>(b + 3)?,
        interval: partition_interval,
        ..Default::default()
    })))
}

/// `PartitionMethod: list '(' BitExpr ')'`
#[inline(always)]
fn r516<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::PartitionMethod(P::new(PartitionMethod {
        tp: PartitionType::List,
        expr: Some(p.get::<Expr>(b + 2)?),
        ..Default::default()
    })))
}

/// `PartitionMethod: list FieldsOrColumns '(' ColumnNameList ')'`
#[inline(always)]
fn r517<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::PartitionMethod(P::new(PartitionMethod {
        tp: PartitionType::List,
        column_names: p.get::<Vec<ColumnName>>(b + 3)?,
        ..Default::default()
    })))
}

/// `PartitionMethod: systemTime interval Expression TimeUnit`
#[inline(always)]
fn r518<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::PartitionMethod(P::new(PartitionMethod {
        tp: PartitionType::SystemTime,
        expr: Some(p.get::<Expr>(b + 2)?),
        unit: *p.peek::<TimeUnitType>(b + 3)?,
        ..Default::default()
    })))
}

/// `PartitionMethod: systemTime limit LengthNum`
#[inline(always)]
fn r519<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::PartitionMethod(P::new(PartitionMethod {
        tp: PartitionType::SystemTime,
        limit: *p.peek::<u64>(b + 2)?,
        ..Default::default()
    })))
}

/// `PartitionMethod: systemTime`
#[inline(always)]
fn r520<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::PartitionMethod(P::new(PartitionMethod {
        tp: PartitionType::SystemTime,
        ..Default::default()
    })))
}

/// `PartitionIntervalOpt: interval '(' IntervalExpr ')' FirstAndLastPartOpt NullPartOpt MaxValPartOpt`
#[inline(always)]
fn r522<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut partition_interval = P::new(PartitionInterval {
        interval_expr: p.get::<PartitionIntervalExpr>(b + 2)?,
        first_range_end: p.peek::<PartitionInterval>(b + 4)?.first_range_end.clone(),
        last_range_end: p.get::<PartitionInterval>(b + 4)?.last_range_end,
        null_part: *p.peek::<bool>(b + 5)?,
        max_val_part: *p.peek::<bool>(b + 6)?,
    });
    let mut start_offset = (p.begin as i64);
    let mut end_offset = (p.look as i64);
    Ok(Val::PartitionIntervalPtr(partition_interval))
}

/// `IntervalExpr: BitExpr`
#[inline(always)]
fn r523<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::PartitionIntervalExpr(P::new(PartitionIntervalExpr {
        expr: Some(p.get::<Expr>(b)?),
        time_unit: TimeUnitType::Invalid,
    })))
}

/// `IntervalExpr: BitExpr TimeUnit`
#[inline(always)]
fn r524<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::PartitionIntervalExpr(P::new(PartitionIntervalExpr {
        expr: Some(p.get::<Expr>(b)?),
        time_unit: *p.peek::<TimeUnitType>(b + 1)?,
    })))
}

/// `FirstAndLastPartOpt: `
#[inline(always)]
fn r529<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::PartitionInterval(P::new(PartitionInterval::default())))
}

/// `FirstAndLastPartOpt: first partition less than '(' BitExpr ')' last partition less than '(' BitExpr ')'`
#[inline(always)]
fn r530<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut first = p.get::<Expr>(b + 5)?;
    let mut last = p.get::<Expr>(b + 12)?;
    Ok(Val::PartitionInterval(P::new(PartitionInterval {
        first_range_end: Some(first),
        last_range_end: Some(last),
        ..Default::default()
    })))
}

/// `SubPartitionOpt: subpartition by SubPartitionMethod SubPartitionNumOpt`
#[inline(always)]
fn r534<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut method = p.get::<P<PartitionMethod>>(b + 2)?;
    method.num = *p.peek::<u64>(b + 3)?;
    Ok(Val::PartitionMethod(method))
}

/// `SubPartitionNumOpt: `
#[inline(always)]
fn r535<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Uint64(0))
}

/// `SubPartitionNumOpt: subpartitions LengthNum`
#[inline(always)]
fn r536<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut res = *p.peek::<u64>(b + 1)?;
    if res == 0 {
        let e = errs::AST_ERR_NO_PARTS.with(&[Arg::S(bytes("subpartitions"))]);
        p.append_error(e);
        return Err(Abort);
    }
    Ok(Val::Uint64(res))
}

/// `PartitionNumOpt: partitions LengthNum`
#[inline(always)]
fn r538<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut res = *p.peek::<u64>(b + 1)?;
    if res == 0 {
        let e = errs::AST_ERR_NO_PARTS.with(&[Arg::S(bytes("partitions"))]);
        p.append_error(e);
        return Err(Abort);
    }
    Ok(Val::Uint64(res))
}

/// `PartitionDefinitionListOpt: '(' PartitionDefinitionList ')'`
#[inline(always)]
fn r540<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::PartitionDefinitionList(
        p.get::<Vec<PartitionDefinition>>(b + 1)?,
    ))
}

/// `PartitionDefinitionList: PartitionDefinition`
#[inline(always)]
fn r541<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::PartitionDefinitionList(vec![
        p.get::<P<PartitionDefinition>>(b)?.into_inner(),
    ]))
}

/// `PartitionDefinitionList: PartitionDefinitionList ',' PartitionDefinition`
#[inline(always)]
fn r542<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::PartitionDefinitionList(pushed(
        p.get::<Vec<PartitionDefinition>>(b)?,
        p.get::<P<PartitionDefinition>>(b + 2)?.into_inner(),
    )))
}

/// `PartitionDefinition: partition Identifier PartDefValuesOpt PartDefOptionList SubPartDefinitionListOpt`
#[inline(always)]
fn r543<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::PartitionDefinition(P::new(PartitionDefinition {
        name: p.ci(b + 1)?,
        clause: p.get::<PartitionDefinitionClause>(b + 2)?,
        options: p.get::<Vec<TableOption>>(b + 3)?,
        sub: p.get::<Vec<SubPartitionDefinition>>(b + 4)?,
    })))
}

/// `SubPartDefinitionListOpt: `
#[inline(always)]
fn r544<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::SubPartitionDefinitionList(Vec::new()))
}

/// `SubPartDefinitionList: SubPartDefinition`
#[inline(always)]
fn r546<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::SubPartitionDefinitionList(vec![
        p.get::<P<SubPartitionDefinition>>(b)?.into_inner(),
    ]))
}

/// `SubPartDefinitionList: SubPartDefinitionList ',' SubPartDefinition`
#[inline(always)]
fn r547<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut list = p.get::<Vec<SubPartitionDefinition>>(b)?;
    Ok(Val::SubPartitionDefinitionList(pushed(
        list,
        p.get::<P<SubPartitionDefinition>>(b + 2)?.into_inner(),
    )))
}

/// `SubPartDefinition: subpartition Identifier PartDefOptionList`
#[inline(always)]
fn r548<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::SubPartitionDefinition(P::new(
        SubPartitionDefinition {
            name: p.ci(b + 1)?,
            options: p.get::<Vec<TableOption>>(b + 2)?,
        },
    )))
}

/// `PartDefOptionList: `
#[inline(always)]
fn r549<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::TableOptionList(Vec::new()))
}

/// `PartDefOptionList: PartDefOptionList PartDefOption`
#[inline(always)]
fn r550<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut list = p.get::<Vec<TableOption>>(b)?;
    Ok(Val::TableOptionList(pushed(
        list,
        p.get::<P<TableOption>>(b + 1)?.into_inner(),
    )))
}

/// `PartDefOption: comment EqOpt stringLit`
#[inline(always)]
fn r551<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::TableOption(P::new(TableOption {
        tp: TableOptionType::Comment,
        str_value: p.ident(b + 2)?,
        ..Default::default()
    })))
}

/// `PartDefOption: engine EqOpt StringName`
#[inline(always)]
fn r552<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::TableOption(P::new(TableOption {
        tp: TableOptionType::Engine,
        str_value: p.ident(b + 2)?,
        ..Default::default()
    })))
}

/// `PartDefOption: storage engine EqOpt StringName`
#[inline(always)]
fn r553<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::TableOption(P::new(TableOption {
        tp: TableOptionType::Engine,
        str_value: p.ident(b + 3)?,
        ..Default::default()
    })))
}

/// `PartDefOption: engine_attribute EqOpt StringName`
#[inline(always)]
fn r554<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::TableOption(P::new(TableOption {
        tp: TableOptionType::EngineAttribute,
        str_value: p.ident(b + 2)?,
        ..Default::default()
    })))
}

/// `PartDefOption: secondaryEngineAttribute EqOpt stringLit`
#[inline(always)]
fn r555<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::TableOption(P::new(TableOption {
        tp: TableOptionType::SecondaryEngineAttribute,
        str_value: p.ident(b + 2)?,
        ..Default::default()
    })))
}

/// `PartDefOption: insertMethod EqOpt StringName`
#[inline(always)]
fn r556<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::TableOption(P::new(TableOption {
        tp: TableOptionType::InsertMethod,
        str_value: p.ident(b + 2)?,
        ..Default::default()
    })))
}

/// `PartDefOption: data directory EqOpt stringLit`
#[inline(always)]
fn r557<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::TableOption(P::new(TableOption {
        tp: TableOptionType::DataDirectory,
        str_value: p.ident(b + 3)?,
        ..Default::default()
    })))
}

/// `PartDefOption: index directory EqOpt stringLit`
#[inline(always)]
fn r558<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::TableOption(P::new(TableOption {
        tp: TableOptionType::IndexDirectory,
        str_value: p.ident(b + 3)?,
        ..Default::default()
    })))
}

/// `PartDefOption: maxRows EqOpt LengthNum`
#[inline(always)]
fn r559<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::TableOption(P::new(TableOption {
        tp: TableOptionType::MaxRows,
        uint_value: *p.peek::<u64>(b + 2)?,
        ..Default::default()
    })))
}

/// `PartDefOption: minRows EqOpt LengthNum`
#[inline(always)]
fn r560<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::TableOption(P::new(TableOption {
        tp: TableOptionType::MinRows,
        uint_value: *p.peek::<u64>(b + 2)?,
        ..Default::default()
    })))
}

/// `PartDefOption: tablespace EqOpt Identifier`
#[inline(always)]
fn r561<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::TableOption(P::new(TableOption {
        tp: TableOptionType::Tablespace,
        str_value: p.ident(b + 2)?,
        ..Default::default()
    })))
}

/// `PartDefOption: nodegroup EqOpt LengthNum`
#[inline(always)]
fn r562<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::TableOption(P::new(TableOption {
        tp: TableOptionType::Nodegroup,
        uint_value: *p.peek::<u64>(b + 2)?,
        ..Default::default()
    })))
}

/// `PartDefOption: PlacementPolicyOption`
#[inline(always)]
fn r563<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut placement_options = p.get::<P<PlacementOption>>(b)?;
    Ok(Val::TableOption(P::new(TableOption {
        tp: TableOptionType::from_number((placement_options.tp) as i64),
        str_value: placement_options.str_value.clone(),
        uint_value: placement_options.uint_value,
        ..Default::default()
    })))
}

/// `PartDefValuesOpt: `
#[inline(always)]
fn r564<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::PartitionDefinitionClauseNone(P::new(
        PartitionDefinitionClauseNone {},
    )))
}

/// `PartDefValuesOpt: values less than maxValue`
#[inline(always)]
fn r565<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::PartitionDefinitionClauseLessThan(P::new(
        PartitionDefinitionClauseLessThan {
            exprs: vec![Expr::from(P::new(MaxValueExpr::default()))],
        },
    )))
}

/// `PartDefValuesOpt: values less than '(' MaxValueOrExpressionList ')'`
#[inline(always)]
fn r566<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::PartitionDefinitionClauseLessThan(P::new(
        PartitionDefinitionClauseLessThan {
            exprs: p.get::<Vec<Expr>>(b + 4)?,
        },
    )))
}

/// `PartDefValuesOpt: defaultKwd`
#[inline(always)]
fn r567<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::PartitionDefinitionClauseIn(P::new(
        PartitionDefinitionClauseIn {
            values: vec![vec![Expr::from(P::new(DefaultExpr::default()))]],
        },
    )))
}

/// `PartDefValuesOpt: values in '(' DefaultOrExpressionList ')'`
#[inline(always)]
fn r568<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let values = p
        .get::<Vec<Expr>>(b + 3)?
        .into_iter()
        .map(|e| match e {
            Expr::Row(r) => r.into_inner().values,
            e => vec![e],
        })
        .collect();
    Ok(Val::PartitionDefinitionClauseIn(P::new(
        PartitionDefinitionClauseIn { values },
    )))
}

/// `PartDefValuesOpt: history`
#[inline(always)]
fn r569<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::PartitionDefinitionClauseHistory(P::new(
        PartitionDefinitionClauseHistory { current: false },
    )))
}

/// `PartDefValuesOpt: current`
#[inline(always)]
fn r570<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::PartitionDefinitionClauseHistory(P::new(
        PartitionDefinitionClauseHistory { current: true },
    )))
}

/// `DuplicateOpt: `
#[inline(always)]
fn r571<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::OnDuplicateKeyHandlingType(
        OnDuplicateKeyHandlingType::Error,
    ))
}

/// `DuplicateOpt: ignore`
#[inline(always)]
fn r572<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::OnDuplicateKeyHandlingType(
        OnDuplicateKeyHandlingType::Ignore,
    ))
}

/// `DuplicateOpt: replace`
#[inline(always)]
fn r573<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::OnDuplicateKeyHandlingType(
        OnDuplicateKeyHandlingType::Replace,
    ))
}

/// `CreateTableSelectOpt: `
#[inline(always)]
fn r576<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::CreateTableStmt(P::new(CreateTableStmt::default())))
}

/// `CreateTableSelectOpt: SetOprStmt`
#[inline(always)]
fn r577<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::CreateTableStmt(P::new(CreateTableStmt {
        select: Some(p.get::<ResultSet>(b)?),
        ..Default::default()
    })))
}

/// `CreateTableSelectOpt: SubSelect`
#[inline(always)]
fn r580<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut sel: Option<ResultSet> = Default::default();
    match p.get::<P<SubqueryExpr>>(b)?.into_inner().query {
        ResultSet::Select(mut x) => {
            x.is_in_braces = true;
            sel = Some(ResultSet::from(x));
        }
        ResultSet::SetOpr(mut x) => {
            x.is_in_braces = true;
            sel = Some(ResultSet::from(x));
        }
        _ => {}
    }
    Ok(Val::CreateTableStmt(P::new(CreateTableStmt {
        select: sel,
        ..Default::default()
    })))
}

/// `CreateViewSelectOpt: SubSelect`
#[inline(always)]
fn r584<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut sel: Option<Stmt> = Default::default();
    match p.get::<P<SubqueryExpr>>(b)?.into_inner().query {
        ResultSet::Select(mut x) => {
            x.is_in_braces = true;
            sel = Some(Stmt::from(x));
        }
        ResultSet::SetOpr(mut x) => {
            x.is_in_braces = true;
            sel = Some(Stmt::from(x));
        }
        _ => {}
    }
    Ok(sel.map_or(Val::None, Val::Stmt))
}

/// `CreateViewStmt: create OrReplace ViewAlgorithm ViewDefiner ViewSQLSecurity view ViewName ViewFieldList as CreateViewSelectOpt ViewCheckOption`
#[inline(always)]
fn r587<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    // Without WITH CHECK OPTION the text goes up to the next token.
    let (check_option, end) = match p.peek_opt::<ViewCheckOption>(b + 10)? {
        Some(o) => (*o, p.start_offset(b + 10)),
        None => (ViewCheckOption::Cascaded, p.look as i64),
    };
    let mut select = p.get::<Stmt>(b + 9)?;
    let src = p.src_at(p.start_offset(b + 9), end)?.trim();
    let text = p.text_of(src);
    if let Some(t) = select.text_mut() {
        *t = text;
    }
    Ok(Val::Stmt(Stmt::from(P::new(CreateViewStmt {
        or_replace: *p.peek::<bool>(b + 1)?,
        view_name: p.get(b + 6)?,
        select,
        algorithm: *p.peek::<ViewAlgorithm>(b + 2)?,
        definer: p.get(b + 3)?,
        security: *p.peek::<ViewSecurity>(b + 4)?,
        cols: p.get_opt::<Vec<CiStr>>(b + 7)?.unwrap_or_default(),
        schema_cols: Vec::new(),
        check_option,
        text: Text::default(),
    }))))
}

/// `ViewAlgorithm: `
#[inline(always)]
fn r590<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::ViewAlgorithm(ViewAlgorithm::Undefined))
}

/// `ViewAlgorithm: algorithm eq merge`
#[inline(always)]
fn r592<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::ViewAlgorithm(ViewAlgorithm::Merge))
}

/// `ViewAlgorithm: algorithm eq temptable`
#[inline(always)]
fn r593<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::ViewAlgorithm(ViewAlgorithm::Temptable))
}

/// `ViewDefiner: `
#[inline(always)]
fn r594<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::UserIdentity(P::new(UserIdentity {
        current_user: true,
        ..Default::default()
    })))
}

/// `ViewSQLSecurity: `
#[inline(always)]
fn r596<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::ViewSecurity(ViewSecurity::Definer))
}

/// `ViewSQLSecurity: sql security invoker`
#[inline(always)]
fn r598<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::ViewSecurity(ViewSecurity::Invoker))
}

/// `ViewFieldList: '(' ColumnList ')'`
#[inline(always)]
fn r601<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::CiStrList(p.get::<Vec<CiStr>>(b + 1)?))
}

/// `ViewCheckOption: with check option`
#[inline(always)]
fn r605<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::ViewCheckOption(ViewCheckOption::Cascaded))
}

/// `ViewCheckOption: with local check option`
#[inline(always)]
fn r607<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::ViewCheckOption(ViewCheckOption::Local))
}

/// `CreateMaterializedViewStmt: create materialized view TableName '(' ColumnList ')' MViewTableOptionListOpt MViewRefreshClauseOpt MViewAttributesOpt as CreateViewSelectOpt`
#[inline(always)]
fn r608<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut opts = p.get::<P<MviewCreateOptions>>(b + 7)?;
    Ok(Val::Stmt(Stmt::from(P::new(CreateMaterializedViewStmt {
        view_name: p.get::<P<TableName>>(b + 3)?,
        cols: p.get::<Vec<CiStr>>(b + 5)?,
        comment: opts.comment.clone(),
        refresh: p.get_opt::<P<MViewRefreshClause>>(b + 8)?,
        attributes: p.get::<Str>(b + 9)?,
        options: opts.into_inner().options,
        select: nn!(ResultSet::try_from(p.get::<Stmt>(b + 11)?).ok()),
        if_not_exists: Default::default(),
        text: Text::default(),
    }))))
}

/// `CreateMaterializedViewStmt: create materialized view ifKwd NotSym exists TableName '(' ColumnList ')' MViewTableOptionListOpt MViewRefreshClauseOpt MViewAttributesOpt as CreateViewSelectOpt`
#[inline(always)]
fn r609<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut opts = p.get::<P<MviewCreateOptions>>(b + 10)?;
    Ok(Val::Stmt(Stmt::from(P::new(CreateMaterializedViewStmt {
        if_not_exists: true,
        view_name: p.get::<P<TableName>>(b + 6)?,
        cols: p.get::<Vec<CiStr>>(b + 8)?,
        comment: opts.comment.clone(),
        refresh: p.get_opt::<P<MViewRefreshClause>>(b + 11)?,
        attributes: p.get::<Str>(b + 12)?,
        options: opts.into_inner().options,
        select: nn!(ResultSet::try_from(p.get::<Stmt>(b + 14)?).ok()),
        text: Text::default(),
    }))))
}

/// `MViewTableOptionListOpt: `
#[inline(always)]
fn r610<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::MviewCreateOptions(P::new(
        MviewCreateOptions::default(),
    )))
}

/// `MViewTableOptionList: MViewTableOptionList MViewTableOption`
#[inline(always)]
fn r613<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut opts = p.get::<P<MviewCreateOptions>>(b)?;
    let mut opt = p.get::<P<MviewCreateOptions>>(b + 1)?;
    if opt.has_comment {
        if opts.has_comment {
            let e = p.errorf(
                "Duplicate COMMENT specified in CREATE MATERIALIZED VIEW",
                &[],
            );
            p.append_error(e);
        }
        opts.has_comment = true;
        opts.comment = opt.comment.clone();
    }
    if opt.has_shard_row_id_bits {
        if opts.has_shard_row_id_bits {
            let e = p.errorf(
                "Duplicate SHARD_ROW_ID_BITS specified in CREATE MATERIALIZED VIEW",
                &[],
            );
            p.append_error(e);
        }
        opts.has_shard_row_id_bits = true;
    }
    if opt.has_pre_split_region {
        if opts.has_pre_split_region {
            let e = p.errorf(
                "Duplicate PRE_SPLIT_REGIONS specified in CREATE MATERIALIZED VIEW",
                &[],
            );
            p.append_error(e);
        }
        opts.has_pre_split_region = true;
    }
    opts.options.extend(opt.into_inner().options);
    Ok(Val::MviewCreateOptions(opts))
}

/// `MViewTableOption: comment EqOpt stringLit`
#[inline(always)]
fn r614<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::MviewCreateOptions(P::new(MviewCreateOptions {
        has_comment: true,
        comment: p.ident(b + 2)?,
        ..Default::default()
    })))
}

/// `MViewTableOption: shardRowIDBits EqOpt LengthNum`
#[inline(always)]
fn r615<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::MviewCreateOptions(P::new(MviewCreateOptions {
        has_shard_row_id_bits: true,
        options: vec![TableOption {
            tp: TableOptionType::ShardRowID,
            uint_value: *p.peek::<u64>(b + 2)?,
            ..Default::default()
        }],
        ..Default::default()
    })))
}

/// `MViewTableOption: preSplitRegions EqOpt LengthNum`
#[inline(always)]
fn r616<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::MviewCreateOptions(P::new(MviewCreateOptions {
        has_pre_split_region: true,
        options: vec![TableOption {
            tp: TableOptionType::PreSplitRegion,
            uint_value: *p.peek::<u64>(b + 2)?,
            ..Default::default()
        }],
        ..Default::default()
    })))
}

/// `MViewRefreshClauseOpt: `
#[inline(always)]
fn r617<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(None.map_or(Val::None, Val::MViewRefreshClause))
}

/// `MViewRefreshClause: refresh fast MViewStartWithOrNextOpt`
#[inline(always)]
fn r621<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut x = P::new(MViewRefreshClause::default());
    if !p.is_nil(b + 2) {
        x = p.get::<P<MViewRefreshClause>>(b + 2)?;
    }
    x.method = MViewRefreshMethod::Fast;
    Ok(Val::MViewRefreshClause(x))
}

/// `MViewStartWithOrNext: start with Expression next Expression`
#[inline(always)]
fn r624<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::MViewRefreshClause(P::new(MViewRefreshClause {
        start_with: Some(p.get::<Expr>(b + 2)?),
        next: Some(p.get::<Expr>(b + 4)?),
        ..Default::default()
    })))
}

/// `MViewStartWithOrNext: next Expression`
#[inline(always)]
fn r625<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::MViewRefreshClause(P::new(MViewRefreshClause {
        next: Some(p.get::<Expr>(b + 1)?),
        ..Default::default()
    })))
}

/// `CreateMaterializedViewLogStmt: create materialized view log IfNotExists on TableName '(' ColumnList ')' MLogCreateOptionListOpt MLogPurgeClauseOpt MLogAccumulationAlertClauseOpt`
#[inline(always)]
fn r626<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut opts = p.get::<P<MlogCreateOptions>>(b + 10)?;
    Ok(Val::Stmt(Stmt::from(P::new(
        CreateMaterializedViewLogStmt {
            if_not_exists: *p.peek::<bool>(b + 4)?,
            table: p.get::<P<TableName>>(b + 6)?,
            cols: p.get::<Vec<CiStr>>(b + 8)?,
            options: opts.into_inner().options,
            purge: p.get_opt::<P<MLogPurgeClause>>(b + 11)?,
            accumulation_alert: p.get_opt::<P<MLogAccumulationAlertClause>>(b + 12)?,
            text: Text::default(),
        },
    ))))
}

/// `MLogCreateOptionListOpt: `
#[inline(always)]
fn r627<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::MlogCreateOptions(P::new(MlogCreateOptions::default())))
}

/// `MLogCreateOptionList: MLogCreateOptionList MLogCreateOption`
#[inline(always)]
fn r630<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut opts = p.get::<P<MlogCreateOptions>>(b)?;
    let mut opt = p.get::<P<MlogCreateOptions>>(b + 1)?;
    if opt.has_shard_row_id_bits {
        if opts.has_shard_row_id_bits {
            let e = p.errorf(
                "Duplicate SHARD_ROW_ID_BITS specified in CREATE MATERIALIZED VIEW LOG",
                &[],
            );
            p.append_error(e);
        }
        opts.has_shard_row_id_bits = true;
    }
    if opt.has_pre_split_region {
        if opts.has_pre_split_region {
            let e = p.errorf(
                "Duplicate PRE_SPLIT_REGIONS specified in CREATE MATERIALIZED VIEW LOG",
                &[],
            );
            p.append_error(e);
        }
        opts.has_pre_split_region = true;
    }
    opts.options.extend(opt.into_inner().options);
    Ok(Val::MlogCreateOptions(opts))
}

/// `MLogCreateOption: shardRowIDBits EqOpt LengthNum`
#[inline(always)]
fn r631<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::MlogCreateOptions(P::new(MlogCreateOptions {
        has_shard_row_id_bits: true,
        options: vec![TableOption {
            tp: TableOptionType::ShardRowID,
            uint_value: *p.peek::<u64>(b + 2)?,
            ..Default::default()
        }],
        ..Default::default()
    })))
}

/// `MLogCreateOption: preSplitRegions EqOpt LengthNum`
#[inline(always)]
fn r632<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::MlogCreateOptions(P::new(MlogCreateOptions {
        has_pre_split_region: true,
        options: vec![TableOption {
            tp: TableOptionType::PreSplitRegion,
            uint_value: *p.peek::<u64>(b + 2)?,
            ..Default::default()
        }],
        ..Default::default()
    })))
}

/// `MLogPurgeClauseOpt: `
#[inline(always)]
fn r633<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(None.map_or(Val::None, Val::MLogPurgeClause))
}

/// `MLogPurgeClause: purge immediate`
#[inline(always)]
fn r635<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::MLogPurgeClause(P::new(MLogPurgeClause {
        immediate: true,
        ..Default::default()
    })))
}

/// `MLogPurgeClause: purge MLogStartWithOpt next Expression`
#[inline(always)]
fn r636<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut start_with: Option<Expr> = Default::default();
    if !p.is_nil(b + 1) {
        start_with = Some(p.get::<Expr>(b + 1)?);
    }
    Ok(Val::MLogPurgeClause(P::new(MLogPurgeClause {
        immediate: false,
        start_with: start_with,
        next: Some(p.get::<Expr>(b + 3)?),
    })))
}

/// `MLogStartWithOpt: start with Expression`
#[inline(always)]
fn r638<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Expr(p.get::<Expr>(b + 2)?))
}

/// `MLogAccumulationAlertClauseOpt: `
#[inline(always)]
fn r639<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(None.map_or(Val::None, Val::MLogAccumulationAlertClause))
}

/// `MLogAccumulationAlertClause: alert rows SignedNum`
#[inline(always)]
fn r641<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::MLogAccumulationAlertClause(P::new(
        MLogAccumulationAlertClause {
            rows: *p.peek::<i64>(b + 2)?,
        },
    )))
}

/// `AlterMaterializedViewStmt: alter materialized view TableName AlterMaterializedViewActionList`
#[inline(always)]
fn r642<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(AlterMaterializedViewStmt {
        view_name: p.get::<P<TableName>>(b + 3)?,
        actions: p.get::<Vec<AlterMaterializedViewAction>>(b + 4)?,
        text: Text::default(),
    }))))
}

/// `AlterMaterializedViewActionList: AlterMaterializedViewAction`
#[inline(always)]
fn r643<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::AlterMaterializedViewActionList(vec![
        p.get::<P<AlterMaterializedViewAction>>(b)?.into_inner(),
    ]))
}

/// `AlterMaterializedViewActionList: AlterMaterializedViewActionList ',' AlterMaterializedViewAction`
#[inline(always)]
fn r644<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::AlterMaterializedViewActionList(pushed(
        p.get::<Vec<AlterMaterializedViewAction>>(b)?,
        p.get::<P<AlterMaterializedViewAction>>(b + 2)?.into_inner(),
    )))
}

/// `AlterMaterializedViewAction: comment EqOpt stringLit`
#[inline(always)]
fn r645<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::AlterMaterializedViewAction(P::new(
        AlterMaterializedViewAction {
            tp: AlterMaterializedViewActionType::Comment,
            comment: p.ident(b + 2)?,
            ..Default::default()
        },
    )))
}

/// `AlterMaterializedViewAction: refresh MViewStartWithOrNextOpt`
#[inline(always)]
fn r646<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut refresh = P::new(MViewRefreshClause {
        method: MViewRefreshMethod::Fast,
        ..Default::default()
    });
    if !p.is_nil(b + 1) {
        let mut schedule = p.get::<P<MViewRefreshClause>>(b + 1)?;
        refresh.start_with = schedule.start_with.clone();
        refresh.next = schedule.into_inner().next;
    }
    Ok(Val::AlterMaterializedViewAction(P::new(
        AlterMaterializedViewAction {
            tp: AlterMaterializedViewActionType::Refresh,
            refresh: Some(refresh),
            ..Default::default()
        },
    )))
}

/// `AlterMaterializedViewAction: attributes EqOpt stringLit`
#[inline(always)]
fn r647<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::AlterMaterializedViewAction(P::new(
        AlterMaterializedViewAction {
            tp: AlterMaterializedViewActionType::Attributes,
            attributes: p.ident(b + 2)?,
            ..Default::default()
        },
    )))
}

/// `AlterMaterializedViewLogStmt: alter materialized view log on TableName AlterMaterializedViewLogActionList`
#[inline(always)]
fn r648<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(
        AlterMaterializedViewLogStmt {
            table: p.get::<P<TableName>>(b + 5)?,
            actions: p.get::<Vec<AlterMaterializedViewLogAction>>(b + 6)?,
            text: Text::default(),
        },
    ))))
}

/// `AlterMaterializedViewLogActionList: AlterMaterializedViewLogAction`
#[inline(always)]
fn r649<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::AlterMaterializedViewLogActionList(vec![
        p.get::<P<AlterMaterializedViewLogAction>>(b)?.into_inner(),
    ]))
}

/// `AlterMaterializedViewLogActionList: AlterMaterializedViewLogActionList ',' AlterMaterializedViewLogAction`
#[inline(always)]
fn r650<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::AlterMaterializedViewLogActionList(pushed(
        p.get::<Vec<AlterMaterializedViewLogAction>>(b)?,
        p.get::<P<AlterMaterializedViewLogAction>>(b + 2)?
            .into_inner(),
    )))
}

/// `AlterMaterializedViewLogAction: AlterMLogPurgeClause`
#[inline(always)]
fn r651<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::AlterMaterializedViewLogAction(P::new(
        AlterMaterializedViewLogAction {
            tp: AlterMaterializedViewLogActionType::Purge,
            purge: Some(p.get::<P<MLogPurgeClause>>(b)?),
            ..Default::default()
        },
    )))
}

/// `AlterMaterializedViewLogAction: add ColumnKeywordOpt '(' ColumnList ')'`
#[inline(always)]
fn r652<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::AlterMaterializedViewLogAction(P::new(
        AlterMaterializedViewLogAction {
            tp: AlterMaterializedViewLogActionType::AddColumn,
            cols: p.get::<Vec<CiStr>>(b + 3)?,
            ..Default::default()
        },
    )))
}

/// `AlterMLogPurgeClause: purge`
#[inline(always)]
fn r654<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::MLogPurgeClause(P::new(MLogPurgeClause::default())))
}

/// `DropMaterializedViewStmt: drop materialized view TableName`
#[inline(always)]
fn r655<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(DropMaterializedViewStmt {
        view_name: p.get::<P<TableName>>(b + 3)?,
        if_exists: Default::default(),
        text: Text::default(),
    }))))
}

/// `DropMaterializedViewStmt: drop materialized view ifKwd exists TableName`
#[inline(always)]
fn r656<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(DropMaterializedViewStmt {
        if_exists: true,
        view_name: p.get::<P<TableName>>(b + 5)?,
        text: Text::default(),
    }))))
}

/// `DropMaterializedViewLogStmt: drop materialized view log IfExists on TableName`
#[inline(always)]
fn r657<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(DropMaterializedViewLogStmt {
        if_exists: *p.peek::<bool>(b + 4)?,
        table: p.get::<P<TableName>>(b + 6)?,
        text: Text::default(),
    }))))
}

/// `PurgeMaterializedViewLogStmt: purge materialized view log on TableName`
#[inline(always)]
fn r658<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(
        PurgeMaterializedViewLogStmt {
            table: p.get::<P<TableName>>(b + 5)?,
            text: Text::default(),
        },
    ))))
}

/// `CancelMaterializedViewJobStmt: cancel materialized view refresh job Int64Num`
#[inline(always)]
fn r659<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(
        CancelMaterializedViewJobStmt {
            tp: CancelMaterializedViewJobType::Refresh,
            job_id: *p.peek::<i64>(b + 5)?,
            ..Default::default()
        },
    ))))
}

/// `CancelMaterializedViewJobStmt: cancel materialized view log purge job Int64Num`
#[inline(always)]
fn r660<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(
        CancelMaterializedViewJobStmt {
            tp: CancelMaterializedViewJobType::LogPurge,
            job_id: *p.peek::<i64>(b + 6)?,
            ..Default::default()
        },
    ))))
}

/// `CompareMaterializedViewStmt: compare materialized view TableName AsOfClause CompareMaterializedViewOutputOpt`
#[inline(always)]
fn r661<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(CompareMaterializedViewStmt {
        view_name: p.get::<P<TableName>>(b + 3)?,
        as_of: p.get::<P<AsOfClause>>(b + 4)?,
        output_table: p.get_opt::<P<TableName>>(b + 5)?,
        text: Text::default(),
    }))))
}

/// `CompareMaterializedViewOutputOpt: `
#[inline(always)]
fn r662<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(None.map_or(Val::None, Val::TableName))
}

/// `CompareMaterializedViewOutputOpt: output into tableKwd TableName`
#[inline(always)]
fn r663<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::TableName(p.get::<P<TableName>>(b + 3)?))
}

/// `RefreshMaterializedViewStmt: refresh materialized view TableName RefreshWithAsyncModeOpt complete RefreshCompleteMode RefreshMaterializedViewObserveOpt`
#[inline(always)]
fn r664<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(RefreshMaterializedViewStmt {
        view_name: p.get::<P<TableName>>(b + 3)?,
        with_async_mode: *p.peek::<bool>(b + 4)?,
        type_: RefreshMaterializedViewType::Complete,
        complete_type: *p.peek::<RefreshMaterializedViewCompleteType>(b + 6)?,
        observe_type: *p.peek::<RefreshMaterializedViewObserveType>(b + 7)?,
        as_of: Default::default(),
        text: Text::default(),
    }))))
}

/// `RefreshMaterializedViewStmt: refresh materialized view TableName RefreshWithAsyncModeOpt fast AsOfClauseOpt RefreshMaterializedViewObserveOpt`
#[inline(always)]
fn r665<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut as_of: Option<P<AsOfClause>> = Default::default();
    if !p.is_nil(b + 6) {
        as_of = Some(p.get::<P<AsOfClause>>(b + 6)?);
    }
    Ok(Val::Stmt(Stmt::from(P::new(RefreshMaterializedViewStmt {
        view_name: p.get::<P<TableName>>(b + 3)?,
        with_async_mode: *p.peek::<bool>(b + 4)?,
        type_: RefreshMaterializedViewType::Fast,
        complete_type: RefreshMaterializedViewCompleteType::InPlace,
        as_of: as_of,
        observe_type: *p.peek::<RefreshMaterializedViewObserveType>(b + 7)?,
        text: Text::default(),
    }))))
}

/// `RefreshMaterializedViewObserveOpt: `
#[inline(always)]
fn r666<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::RefreshMaterializedViewObserveType(
        RefreshMaterializedViewObserveType::None,
    ))
}

/// `RefreshMaterializedViewObserveOpt: dry run`
#[inline(always)]
fn r667<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::RefreshMaterializedViewObserveType(
        RefreshMaterializedViewObserveType::DryRun,
    ))
}

/// `RefreshMaterializedViewObserveOpt: with profile`
#[inline(always)]
fn r668<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::RefreshMaterializedViewObserveType(
        RefreshMaterializedViewObserveType::Profile,
    ))
}

/// `RefreshCompleteMode: in place`
#[inline(always)]
fn r671<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::RefreshMaterializedViewCompleteType(
        RefreshMaterializedViewCompleteType::InPlace,
    ))
}

/// `RefreshCompleteMode: out of place`
#[inline(always)]
fn r672<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::RefreshMaterializedViewCompleteType(
        RefreshMaterializedViewCompleteType::OutOfPlace,
    ))
}

/// `RefreshCompleteMode: delta apply`
#[inline(always)]
fn r673<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::RefreshMaterializedViewCompleteType(
        RefreshMaterializedViewCompleteType::DeltaApply,
    ))
}

/// `DoStmt: do ExpressionList`
#[inline(always)]
fn r674<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(DoStmt {
        exprs: p.get::<Vec<Expr>>(b + 1)?,
        ..Default::default()
    }))))
}

/// `DeleteWithoutUsingStmt: deleteKwd TableOptimizerHintsOpt PriorityOpt QuickOptional IgnoreOptional from TableName PartitionNameListOpt TableAsNameOptDelete IndexHintListOpt WhereClauseOptional OrderByOptional LimitClause ReturningClause`
#[inline(always)]
fn r675<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut tn = p.get::<P<TableName>>(b + 6)?;
    tn.index_hints = p.get::<Vec<IndexHint>>(b + 9)?;
    tn.partition_names = p.get::<Vec<CiStr>>(b + 7)?;
    let mut join = P::new(Join {
        left: Some(ResultSet::from(P::new(TableSource {
            source: ResultSet::from(tn),
            as_name: p.get::<CiStr>(b + 8)?,
            lateral: Default::default(),
            column_names: Default::default(),
        }))),
        right: None,
        ..Default::default()
    });
    let mut x = P::new(DeleteStmt {
        table_refs: P::new(TableRefsClause {
            table_refs: Some(join),
        }),
        priority: *p.peek::<PriorityEnum>(b + 2)?,
        quick: *p.peek::<bool>(b + 3)?,
        ignore_err: *p.peek::<bool>(b + 4)?,
        tables: Default::default(),
        where_: Default::default(),
        order: Default::default(),
        limit: Default::default(),
        is_multi_table: Default::default(),
        before_from: Default::default(),
        table_hints: Default::default(),
        with: Default::default(),
        returning: Default::default(),
        text: Text::default(),
    });
    if !p.is_nil(b + 1) {
        x.table_hints = p.get::<Vec<TableOptimizerHint>>(b + 1)?;
    }
    if !p.is_nil(b + 10) {
        x.where_ = Some(p.get::<Expr>(b + 10)?);
    }
    if !p.is_nil(b + 11) {
        x.order = Some(p.get::<P<OrderByClause>>(b + 11)?);
    }
    if !p.is_nil(b + 12) {
        x.limit = Some(p.get::<P<Limit>>(b + 12)?);
    }
    if !p.is_nil(b + 13) {
        x.returning = p.get::<Vec<SelectField>>(b + 13)?;
    }
    Ok(Val::Stmt(Stmt::from(x)))
}

/// `DeleteWithoutUsingStmt: deleteKwd TableOptimizerHintsOpt PriorityOpt QuickOptional IgnoreOptional TableAliasRefList from TableRefs WhereClauseOptional`
#[inline(always)]
fn r676<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut x = P::new(DeleteStmt {
        priority: *p.peek::<PriorityEnum>(b + 2)?,
        quick: *p.peek::<bool>(b + 3)?,
        ignore_err: *p.peek::<bool>(b + 4)?,
        is_multi_table: true,
        before_from: true,
        tables: Some(P::new(DeleteTableList {
            tables: p.get::<Vec<TableName>>(b + 5)?,
        })),
        table_refs: P::new(TableRefsClause {
            table_refs: Some(p.get::<P<Join>>(b + 7)?),
        }),
        where_: Default::default(),
        order: Default::default(),
        limit: Default::default(),
        table_hints: Default::default(),
        with: Default::default(),
        returning: Default::default(),
        text: Text::default(),
    });
    if !p.is_nil(b + 1) {
        x.table_hints = p.get::<Vec<TableOptimizerHint>>(b + 1)?;
    }
    if !p.is_nil(b + 8) {
        x.where_ = Some(p.get::<Expr>(b + 8)?);
    }
    Ok(Val::Stmt(Stmt::from(x)))
}

/// `DeleteWithUsingStmt: deleteKwd TableOptimizerHintsOpt PriorityOpt QuickOptional IgnoreOptional from TableAliasRefList using TableRefs WhereClauseOptional`
#[inline(always)]
fn r677<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut x = P::new(DeleteStmt {
        priority: *p.peek::<PriorityEnum>(b + 2)?,
        quick: *p.peek::<bool>(b + 3)?,
        ignore_err: *p.peek::<bool>(b + 4)?,
        is_multi_table: true,
        tables: Some(P::new(DeleteTableList {
            tables: p.get::<Vec<TableName>>(b + 6)?,
        })),
        table_refs: P::new(TableRefsClause {
            table_refs: Some(p.get::<P<Join>>(b + 8)?),
        }),
        where_: Default::default(),
        order: Default::default(),
        limit: Default::default(),
        before_from: Default::default(),
        table_hints: Default::default(),
        with: Default::default(),
        returning: Default::default(),
        text: Text::default(),
    });
    if !p.is_nil(b + 1) {
        x.table_hints = p.get::<Vec<TableOptimizerHint>>(b + 1)?;
    }
    if !p.is_nil(b + 9) {
        x.where_ = Some(p.get::<Expr>(b + 9)?);
    }
    Ok(Val::Stmt(Stmt::from(x)))
}

/// `DeleteFromStmt: WithClause DeleteWithoutUsingStmt`
#[inline(always)]
fn r680<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut d = p.get::<P<DeleteStmt>>(b + 1)?;
    d.with = Some(p.get::<P<WithClause>>(b)?);
    Ok(Val::Stmt(Stmt::from(d)))
}

/// `DropDatabaseStmt: drop DatabaseSym IfExists DBName`
#[inline(always)]
fn r683<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(DropDatabaseStmt {
        if_exists: *p.peek::<bool>(b + 2)?,
        name: p.ci(b + 3)?,
        ..Default::default()
    }))))
}

/// `DropIndexStmt: drop index IfExists Identifier on TableName IndexLockAndAlgorithmOpt`
#[inline(always)]
fn r684<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut index_lock_and_algorithm: Option<P<IndexLockAndAlgorithm>> = Default::default();
    if !p.is_nil(b + 6) {
        index_lock_and_algorithm = Some(p.get::<P<IndexLockAndAlgorithm>>(b + 6)?);
        if nn!(index_lock_and_algorithm.as_ref()).lock_tp == LockType::Default
            && nn!(index_lock_and_algorithm.as_ref()).algorithm_tp == AlgorithmType::Default
        {
            index_lock_and_algorithm = None;
        }
    }
    Ok(Val::Stmt(Stmt::from(P::new(DropIndexStmt {
        if_exists: *p.peek::<bool>(b + 2)?,
        index_name: p.ident(b + 3)?,
        table: p.get::<P<TableName>>(b + 5)?,
        lock_alg: index_lock_and_algorithm,
        is_hypo: Default::default(),
        text: Text::default(),
    }))))
}

/// `DropIndexStmt: drop hypo index IfExists Identifier on TableName`
#[inline(always)]
fn r685<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(DropIndexStmt {
        if_exists: *p.peek::<bool>(b + 3)?,
        index_name: p.ident(b + 4)?,
        table: p.get::<P<TableName>>(b + 6)?,
        is_hypo: true,
        lock_alg: Default::default(),
        text: Text::default(),
    }))))
}

/// `DropTableStmt: drop OptTemporary TableOrTables IfExists TableNameList RestrictOrCascadeOpt`
#[inline(always)]
fn r686<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(DropTableStmt {
        if_exists: *p.peek::<bool>(b + 3)?,
        tables: p.get::<Vec<TableName>>(b + 4)?,
        is_view: false,
        temporary_keyword: *p.peek::<TemporaryKeyword>(b + 1)?,
        ..Default::default()
    }))))
}

/// `OptTemporary: `
#[inline(always)]
fn r687<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::TemporaryKeyword(TemporaryKeyword::None))
}

/// `OptTemporary: temporary`
#[inline(always)]
fn r688<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::TemporaryKeyword(TemporaryKeyword::Local))
}

/// `OptTemporary: global temporary`
#[inline(always)]
fn r689<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::TemporaryKeyword(TemporaryKeyword::Global))
}

/// `DropViewStmt: drop view TableNameList RestrictOrCascadeOpt`
#[inline(always)]
fn r690<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(DropTableStmt {
        tables: p.get::<Vec<TableName>>(b + 2)?,
        is_view: true,
        ..Default::default()
    }))))
}

/// `DropViewStmt: drop view ifKwd exists TableNameList RestrictOrCascadeOpt`
#[inline(always)]
fn r691<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(DropTableStmt {
        if_exists: true,
        tables: p.get::<Vec<TableName>>(b + 4)?,
        is_view: true,
        ..Default::default()
    }))))
}

/// `DropUserStmt: drop user UsernameList`
#[inline(always)]
fn r692<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(DropUserStmt {
        is_drop_role: false,
        if_exists: false,
        user_list: p.get::<Vec<UserIdentity>>(b + 2)?,
        ..Default::default()
    }))))
}

/// `DropUserStmt: drop user ifKwd exists UsernameList`
#[inline(always)]
fn r693<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(DropUserStmt {
        is_drop_role: false,
        if_exists: true,
        user_list: p.get::<Vec<UserIdentity>>(b + 4)?,
        ..Default::default()
    }))))
}

/// `DropRoleStmt: drop role RolenameList`
#[inline(always)]
fn r694<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut tmp = Vec::new();
    let mut role_list = p.get::<Vec<RoleIdentity>>(b + 2)?;
    for mut r in role_list {
        tmp.push(UserIdentity {
            username: r.username.clone(),
            hostname: r.hostname,
            ..Default::default()
        });
    }
    Ok(Val::Stmt(Stmt::from(P::new(DropUserStmt {
        is_drop_role: true,
        if_exists: false,
        user_list: tmp,
        ..Default::default()
    }))))
}

/// `DropRoleStmt: drop role ifKwd exists RolenameList`
#[inline(always)]
fn r695<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut tmp = Vec::new();
    let mut role_list = p.get::<Vec<RoleIdentity>>(b + 4)?;
    for mut r in role_list {
        tmp.push(UserIdentity {
            username: r.username.clone(),
            hostname: r.hostname,
            ..Default::default()
        });
    }
    Ok(Val::Stmt(Stmt::from(P::new(DropUserStmt {
        is_drop_role: true,
        if_exists: true,
        user_list: tmp,
        ..Default::default()
    }))))
}

/// `DropStatsStmt: drop stats TableNameList`
#[inline(always)]
fn r696<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(DropStatsStmt {
        tables: p.get::<Vec<TableName>>(b + 2)?,
        ..Default::default()
    }))))
}

/// `DropStatsStmt: drop stats TableName partition PartitionNameList`
#[inline(always)]
fn r697<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let e = errs::ERR_WARN_DEPRECATED_SYNTAX_NO_REPLACEMENT.with(&[
        Arg::S(bytes("'DROP STATS ... PARTITION ...'")),
        Arg::S(bytes("")),
    ]);
    p.append_error(e);
    p.last_error_as_warn();
    Ok(Val::Stmt(Stmt::from(P::new(DropStatsStmt {
        tables: vec![p.get::<P<TableName>>(b + 2)?.into_inner()],
        partition_names: p.get::<Vec<CiStr>>(b + 4)?,
        ..Default::default()
    }))))
}

/// `DropStatsStmt: drop stats TableName global`
#[inline(always)]
fn r698<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let e = errs::ERR_WARN_DEPRECATED_SYNTAX.with(&[
        Arg::S(bytes("DROP STATS ... GLOBAL")),
        Arg::S(bytes("DROP STATS ...")),
    ]);
    p.append_error(e);
    p.last_error_as_warn();
    Ok(Val::Stmt(Stmt::from(P::new(DropStatsStmt {
        tables: vec![p.get::<P<TableName>>(b + 2)?.into_inner()],
        is_global_stats: true,
        ..Default::default()
    }))))
}

/// `TraceStmt: trace TraceableStmt`
#[inline(always)]
fn r707<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    traced(p, b + 1, |_| {
        Ok(TraceStmt {
            format: Str::from_static("row"),
            ..Default::default()
        })
    })
}

/// `TraceStmt: trace format eq stringLit TraceableStmt`
#[inline(always)]
fn r708<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    traced(p, b + 4, |p| {
        Ok(TraceStmt {
            format: p.ident(b + 3)?,
            ..Default::default()
        })
    })
}

/// `TraceStmt: trace plan TraceableStmt`
#[inline(always)]
fn r709<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    traced(p, b + 2, |_| {
        Ok(TraceStmt {
            trace_plan: true,
            ..Default::default()
        })
    })
}

/// `TraceStmt: trace plan target eq stringLit TraceableStmt`
#[inline(always)]
fn r710<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    traced(p, b + 5, |p| {
        Ok(TraceStmt {
            trace_plan: true,
            trace_plan_target: p.ident(b + 4)?,
            ..Default::default()
        })
    })
}

/// `ExplainStmt: ExplainSym explore SelectStmt`
#[inline(always)]
fn r714<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut start_offset = p.start_offset(b + 2);
    let mut stmt = p.get::<Stmt>(b + 2)?;
    let src = p.src_at(start_offset, p.src.len() as i64)?.trim();
    let text = p.text_of(src);
    if let Some(x) = stmt.text_mut() {
        *x = text;
    };
    Ok(Val::Stmt(Stmt::from(P::new(ExplainStmt {
        stmt: Some(stmt),
        explore: true,
        ..Default::default()
    }))))
}

/// `ExplainStmt: ExplainSym explore stringLit`
#[inline(always)]
fn r715<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(ExplainStmt {
        sql_digest: p.ident(b + 2)?,
        explore: true,
        ..Default::default()
    }))))
}

/// `ExplainStmt: ExplainSym explore replayer stringLit`
#[inline(always)]
fn r716<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(ExplainStmt {
        replayer_file: p.ident(b + 3)?,
        explore: true,
        ..Default::default()
    }))))
}

/// `ExplainStmt: ExplainSym explore analyze SelectStmt`
#[inline(always)]
fn r717<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut start_offset = p.start_offset(b + 3);
    let mut stmt = p.get::<Stmt>(b + 3)?;
    let src = p.src_at(start_offset, p.src.len() as i64)?.trim();
    let text = p.text_of(src);
    if let Some(x) = stmt.text_mut() {
        *x = text;
    };
    Ok(Val::Stmt(Stmt::from(P::new(ExplainStmt {
        stmt: Some(stmt),
        explore: true,
        analyze: true,
        ..Default::default()
    }))))
}

/// `ExplainStmt: ExplainSym explore analyze stringLit`
#[inline(always)]
fn r718<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(ExplainStmt {
        sql_digest: p.ident(b + 3)?,
        explore: true,
        analyze: true,
        ..Default::default()
    }))))
}

/// `ExplainStmt: ExplainSym TableName`
#[inline(always)]
fn r719<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(ExplainStmt {
        stmt: Some(Stmt::from(P::new(ShowStmt {
            tp: ShowStmtType::Columns,
            table: Some(p.get::<P<TableName>>(b + 1)?),
            ..Default::default()
        }))),
        ..Default::default()
    }))))
}

/// `ExplainStmt: ExplainSym TableName ColumnName`
#[inline(always)]
fn r720<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(ExplainStmt {
        stmt: Some(Stmt::from(P::new(ShowStmt {
            tp: ShowStmtType::Columns,
            table: Some(p.get::<P<TableName>>(b + 1)?),
            column: Some(p.get::<P<ColumnName>>(b + 2)?),
            ..Default::default()
        }))),
        ..Default::default()
    }))))
}

/// `ExplainStmt: ExplainSym ExplainableStmt`
#[inline(always)]
fn r721<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(ExplainStmt {
        stmt: p.get_opt::<Stmt>(b + 1)?,
        format: Str::from_static("row"),
        ..Default::default()
    }))))
}

/// `ExplainStmt: ExplainSym stringLit`
#[inline(always)]
fn r722<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(ExplainStmt {
        plan_digest: p.ident(b + 1)?,
        format: Str::from_static("row"),
        ..Default::default()
    }))))
}

/// `ExplainStmt: ExplainSym forKwd connection NUM`
#[inline(always)]
fn r723<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(ExplainForStmt {
        format: Str::from_static("row"),
        connection_id: get_uint64_from_num(p.raw(b + 3)),
        ..Default::default()
    }))))
}

/// `ExplainStmt: ExplainSym format eq stringLit forKwd connection NUM`
#[inline(always)]
fn r724<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(ExplainForStmt {
        format: p.ident(b + 3)?,
        connection_id: get_uint64_from_num(p.raw(b + 6)),
        ..Default::default()
    }))))
}

/// `ExplainStmt: ExplainSym format eq stringLit ExplainableStmt`
#[inline(always)]
fn r725<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(ExplainStmt {
        stmt: p.get_opt::<Stmt>(b + 4)?,
        format: p.ident(b + 3)?,
        ..Default::default()
    }))))
}

/// `ExplainStmt: ExplainSym format eq ExplainFormatType stringLit`
#[inline(always)]
fn r728<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(ExplainStmt {
        plan_digest: p.ident(b + 4)?,
        format: p.ident(b + 3)?,
        ..Default::default()
    }))))
}

/// `ExplainStmt: ExplainSym analyze ExplainableStmt`
#[inline(always)]
fn r730<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(ExplainStmt {
        stmt: p.get_opt::<Stmt>(b + 2)?,
        format: Str::from_static("row"),
        analyze: true,
        ..Default::default()
    }))))
}

/// `ExplainStmt: ExplainSym analyze stringLit`
#[inline(always)]
fn r731<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(ExplainStmt {
        plan_digest: p.ident(b + 2)?,
        format: Str::from_static("row"),
        analyze: true,
        ..Default::default()
    }))))
}

/// `ExplainStmt: ExplainSym analyze format eq ExplainFormatType ExplainableStmt`
#[inline(always)]
fn r732<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(ExplainStmt {
        stmt: p.get_opt::<Stmt>(b + 5)?,
        format: p.ident(b + 4)?,
        analyze: true,
        ..Default::default()
    }))))
}

/// `ExplainStmt: ExplainSym analyze format eq ExplainFormatType stringLit`
#[inline(always)]
fn r733<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(ExplainStmt {
        plan_digest: p.ident(b + 5)?,
        format: p.ident(b + 4)?,
        analyze: true,
        ..Default::default()
    }))))
}

/// `SavepointStmt: savepoint Identifier`
#[inline(always)]
fn r746<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(SavepointStmt {
        name: p.ident(b + 1)?,
        ..Default::default()
    }))))
}

/// `ReleaseSavepointStmt: release savepoint Identifier`
#[inline(always)]
fn r747<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(ReleaseSavepointStmt {
        name: p.ident(b + 2)?,
        ..Default::default()
    }))))
}

/// `BRIEStmt: backup BRIETables to stringLit BRIEOptions`
#[inline(always)]
fn r748<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut stmt = p.get::<P<BRIEStmt>>(b + 1)?;
    stmt.kind = BRIEKind::Backup;
    stmt.storage = p.ident(b + 3)?;
    stmt.options = p.get::<Vec<BRIEOption>>(b + 4)?;
    Ok(Val::Stmt(Stmt::from(stmt)))
}

/// `BRIEStmt: backup logs to stringLit BRIEOptions`
#[inline(always)]
fn r749<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut stmt = P::new(BRIEStmt::default());
    stmt.kind = BRIEKind::StreamStart;
    stmt.storage = p.ident(b + 3)?;
    stmt.options = p.get::<Vec<BRIEOption>>(b + 4)?;
    Ok(Val::Stmt(Stmt::from(stmt)))
}

/// `BRIEStmt: stop backup logs`
#[inline(always)]
fn r750<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut stmt = P::new(BRIEStmt::default());
    stmt.kind = BRIEKind::StreamStop;
    Ok(Val::Stmt(Stmt::from(stmt)))
}

/// `BRIEStmt: pause backup logs BRIEOptions`
#[inline(always)]
fn r751<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut stmt = P::new(BRIEStmt::default());
    stmt.kind = BRIEKind::StreamPause;
    stmt.options = p.get::<Vec<BRIEOption>>(b + 3)?;
    Ok(Val::Stmt(Stmt::from(stmt)))
}

/// `BRIEStmt: resume backup logs`
#[inline(always)]
fn r752<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut stmt = P::new(BRIEStmt::default());
    stmt.kind = BRIEKind::StreamResume;
    Ok(Val::Stmt(Stmt::from(stmt)))
}

/// `BRIEStmt: purge backup logs from stringLit BRIEOptions`
#[inline(always)]
fn r753<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut stmt = P::new(BRIEStmt::default());
    stmt.kind = BRIEKind::StreamPurge;
    stmt.storage = p.ident(b + 4)?;
    stmt.options = p.get::<Vec<BRIEOption>>(b + 5)?;
    Ok(Val::Stmt(Stmt::from(stmt)))
}

/// `BRIEStmt: show backup logs status`
#[inline(always)]
fn r754<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut stmt = P::new(BRIEStmt::default());
    stmt.kind = BRIEKind::StreamStatus;
    Ok(Val::Stmt(Stmt::from(stmt)))
}

/// `BRIEStmt: show backup logs metadata from stringLit`
#[inline(always)]
fn r755<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut stmt = P::new(BRIEStmt::default());
    stmt.kind = BRIEKind::StreamMetaData;
    stmt.storage = p.ident(b + 5)?;
    Ok(Val::Stmt(Stmt::from(stmt)))
}

/// `BRIEStmt: show br job Int64Num`
#[inline(always)]
fn r756<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut stmt = P::new(BRIEStmt::default());
    stmt.kind = BRIEKind::ShowJob;
    stmt.job_id = *p.peek::<i64>(b + 3)?;
    Ok(Val::Stmt(Stmt::from(stmt)))
}

/// `BRIEStmt: show br job query Int64Num`
#[inline(always)]
fn r757<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut stmt = P::new(BRIEStmt::default());
    stmt.kind = BRIEKind::ShowQuery;
    stmt.job_id = *p.peek::<i64>(b + 4)?;
    Ok(Val::Stmt(Stmt::from(stmt)))
}

/// `BRIEStmt: cancel br job Int64Num`
#[inline(always)]
fn r758<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut stmt = P::new(BRIEStmt::default());
    stmt.kind = BRIEKind::CancelJob;
    stmt.job_id = *p.peek::<i64>(b + 3)?;
    Ok(Val::Stmt(Stmt::from(stmt)))
}

/// `BRIEStmt: show backup metadata from stringLit`
#[inline(always)]
fn r759<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut stmt = P::new(BRIEStmt::default());
    stmt.kind = BRIEKind::ShowBackupMeta;
    stmt.storage = p.ident(b + 4)?;
    Ok(Val::Stmt(Stmt::from(stmt)))
}

/// `BRIEStmt: restore BRIETables from stringLit BRIEOptions`
#[inline(always)]
fn r760<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut stmt = p.get::<P<BRIEStmt>>(b + 1)?;
    stmt.kind = BRIEKind::Restore;
    stmt.storage = p.ident(b + 3)?;
    stmt.options = p.get::<Vec<BRIEOption>>(b + 4)?;
    Ok(Val::Stmt(Stmt::from(stmt)))
}

/// `BRIEStmt: restore point from stringLit BRIEOptions`
#[inline(always)]
fn r761<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut stmt = P::new(BRIEStmt::default());
    stmt.kind = BRIEKind::RestorePIT;
    stmt.storage = p.ident(b + 3)?;
    stmt.options = p.get::<Vec<BRIEOption>>(b + 4)?;
    Ok(Val::Stmt(Stmt::from(stmt)))
}

/// `BRIETables: DatabaseSym '*'`
#[inline(always)]
fn r762<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::BRIEStmt(P::new(BRIEStmt::default())))
}

/// `BRIETables: DatabaseSym DBNameList`
#[inline(always)]
fn r763<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::BRIEStmt(P::new(BRIEStmt {
        schemas: p.get::<Vec<Str>>(b + 1)?,
        ..Default::default()
    })))
}

/// `BRIETables: tableKwd TableNameList`
#[inline(always)]
fn r764<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::BRIEStmt(P::new(BRIEStmt {
        tables: p.get::<Vec<TableName>>(b + 1)?,
        ..Default::default()
    })))
}

/// `DBNameList: DBName`
#[inline(always)]
fn r765<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::StrList(vec![p.ident(b)?]))
}

/// `DBNameList: DBNameList ',' DBName`
#[inline(always)]
fn r766<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::StrList(pushed(p.get::<Vec<Str>>(b)?, p.ident(b + 2)?)))
}

/// `BRIEOptions: `
#[inline(always)]
fn r767<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::BRIEOptionList(Vec::new()))
}

/// `BRIEOptions: BRIEOptions BRIEOption`
#[inline(always)]
fn r768<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::BRIEOptionList(pushed(
        p.get::<Vec<BRIEOption>>(b)?,
        p.get::<P<BRIEOption>>(b + 1)?.into_inner(),
    )))
}

/// `BRIEIntegerOptionName: concurrency`
#[inline(always)]
fn r769<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::BRIEOptionType(BRIEOptionType::Concurrency))
}

/// `BRIEIntegerOptionName: resume`
#[inline(always)]
fn r770<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::BRIEOptionType(BRIEOptionType::Resume))
}

/// `BRIEIntegerOptionName: checksumConcurrency`
#[inline(always)]
fn r771<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::BRIEOptionType(BRIEOptionType::ChecksumConcurrency))
}

/// `BRIEIntegerOptionName: compressionLevel`
#[inline(always)]
fn r772<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::BRIEOptionType(BRIEOptionType::CompressionLevel))
}

/// `BRIEBooleanOptionName: sendCredentialsToTiKV`
#[inline(always)]
fn r773<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::BRIEOptionType(BRIEOptionType::SendCreds))
}

/// `BRIEBooleanOptionName: online`
#[inline(always)]
fn r774<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::BRIEOptionType(BRIEOptionType::Online))
}

/// `BRIEBooleanOptionName: checkpoint`
#[inline(always)]
fn r775<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::BRIEOptionType(BRIEOptionType::Checkpoint))
}

/// `BRIEBooleanOptionName: skipSchemaFiles`
#[inline(always)]
fn r776<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::BRIEOptionType(BRIEOptionType::SkipSchemaFiles))
}

/// `BRIEBooleanOptionName: strictFormat`
#[inline(always)]
fn r777<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::BRIEOptionType(BRIEOptionType::StrictFormat))
}

/// `BRIEBooleanOptionName: csvNotNull`
#[inline(always)]
fn r778<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::BRIEOptionType(BRIEOptionType::CSVNotNull))
}

/// `BRIEBooleanOptionName: csvBackslashEscape`
#[inline(always)]
fn r779<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::BRIEOptionType(BRIEOptionType::CSVBackslashEscape))
}

/// `BRIEBooleanOptionName: csvTrimLastSeparators`
#[inline(always)]
fn r780<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::BRIEOptionType(BRIEOptionType::CSVTrimLastSeparators))
}

/// `BRIEBooleanOptionName: waitTiflashReady`
#[inline(always)]
fn r781<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::BRIEOptionType(BRIEOptionType::WaitTiflashReady))
}

/// `BRIEBooleanOptionName: withSysTable`
#[inline(always)]
fn r782<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::BRIEOptionType(BRIEOptionType::WithSysTable))
}

/// `BRIEBooleanOptionName: ignoreStats`
#[inline(always)]
fn r783<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::BRIEOptionType(BRIEOptionType::IgnoreStats))
}

/// `BRIEBooleanOptionName: loadStats`
#[inline(always)]
fn r784<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::BRIEOptionType(BRIEOptionType::LoadStats))
}

/// `BRIEStringOptionName: tikvImporter`
#[inline(always)]
fn r785<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::BRIEOptionType(BRIEOptionType::TiKVImporter))
}

/// `BRIEStringOptionName: csvSeparator`
#[inline(always)]
fn r786<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::BRIEOptionType(BRIEOptionType::CSVSeparator))
}

/// `BRIEStringOptionName: csvDelimiter`
#[inline(always)]
fn r787<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::BRIEOptionType(BRIEOptionType::CSVDelimiter))
}

/// `BRIEStringOptionName: csvNull`
#[inline(always)]
fn r788<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::BRIEOptionType(BRIEOptionType::CSVNull))
}

/// `BRIEStringOptionName: compressionType`
#[inline(always)]
fn r789<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::BRIEOptionType(BRIEOptionType::Compression))
}

/// `BRIEStringOptionName: encryptionMethod`
#[inline(always)]
fn r790<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::BRIEOptionType(BRIEOptionType::EncryptionMethod))
}

/// `BRIEStringOptionName: encryptionKeyFile`
#[inline(always)]
fn r791<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::BRIEOptionType(BRIEOptionType::EncryptionKeyFile))
}

/// `BRIEKeywordOptionName: backend`
#[inline(always)]
fn r792<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::BRIEOptionType(BRIEOptionType::Backend))
}

/// `BRIEKeywordOptionName: onDuplicate`
#[inline(always)]
fn r793<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::BRIEOptionType(BRIEOptionType::OnDuplicate))
}

/// `BRIEOption: BRIEIntegerOptionName EqOpt LengthNum`
#[inline(always)]
fn r795<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::BRIEOption(P::new(BRIEOption {
        tp: *p.peek::<BRIEOptionType>(b)?,
        uint_value: *p.peek::<u64>(b + 2)?,
        ..Default::default()
    })))
}

/// `BRIEOption: BRIEBooleanOptionName EqOpt Boolean`
#[inline(always)]
fn r796<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut value = 0;
    if *p.peek::<bool>(b + 2)? {
        value = 1;
    }
    Ok(Val::BRIEOption(P::new(BRIEOption {
        tp: *p.peek::<BRIEOptionType>(b)?,
        uint_value: value,
        ..Default::default()
    })))
}

/// `BRIEOption: BRIEStringOptionName EqOpt stringLit`
#[inline(always)]
fn r797<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::BRIEOption(P::new(BRIEOption {
        tp: *p.peek::<BRIEOptionType>(b)?,
        str_value: p.ident(b + 2)?,
        ..Default::default()
    })))
}

/// `BRIEOption: BRIEKeywordOptionName EqOpt StringNameOrBRIEOptionKeyword`
#[inline(always)]
fn r798<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::BRIEOption(P::new(BRIEOption {
        tp: *p.peek::<BRIEOptionType>(b)?,
        str_value: to_lower(p.ident_ref(b + 2)?),
        ..Default::default()
    })))
}

/// `BRIEOption: snapshot EqOpt LengthNum TimestampUnit ago`
#[inline(always)]
fn r799<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut unit = match p.peek::<TimeUnitType>(b + 3)?.duration() {
        Ok(v) => v,
        Err(err) => {
            let e = err;
            p.append_error(e);
            return Err(Abort);
        }
    };
    Ok(Val::BRIEOption(P::new(BRIEOption {
        tp: BRIEOptionType::BackupTimeAgo,
        uint_value: (*p.peek::<u64>(b + 2)? * (unit as u64)),
        ..Default::default()
    })))
}

/// `BRIEOption: snapshot EqOpt stringLit`
#[inline(always)]
fn r800<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::BRIEOption(P::new(BRIEOption {
        tp: BRIEOptionType::BackupTS,
        str_value: p.ident(b + 2)?,
        ..Default::default()
    })))
}

/// `BRIEOption: snapshot EqOpt LengthNum`
#[inline(always)]
fn r801<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::BRIEOption(P::new(BRIEOption {
        tp: BRIEOptionType::BackupTSO,
        uint_value: *p.peek::<u64>(b + 2)?,
        ..Default::default()
    })))
}

/// `BRIEOption: lastBackup EqOpt stringLit`
#[inline(always)]
fn r802<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::BRIEOption(P::new(BRIEOption {
        tp: BRIEOptionType::LastBackupTS,
        str_value: p.ident(b + 2)?,
        ..Default::default()
    })))
}

/// `BRIEOption: lastBackup EqOpt LengthNum`
#[inline(always)]
fn r803<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::BRIEOption(P::new(BRIEOption {
        tp: BRIEOptionType::LastBackupTSO,
        uint_value: *p.peek::<u64>(b + 2)?,
        ..Default::default()
    })))
}

/// `BRIEOption: rateLimit EqOpt LengthNum mb '/' second`
#[inline(always)]
fn r804<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::BRIEOption(P::new(BRIEOption {
        tp: BRIEOptionType::RateLimit,
        uint_value: (*p.peek::<u64>(b + 2)? * 1048576),
        ..Default::default()
    })))
}

/// `BRIEOption: csvHeader EqOpt FieldsOrColumns`
#[inline(always)]
fn r805<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::BRIEOption(P::new(BRIEOption {
        tp: BRIEOptionType::CSVHeader,
        uint_value: 18446744073709551615,
        ..Default::default()
    })))
}

/// `BRIEOption: csvHeader EqOpt LengthNum`
#[inline(always)]
fn r806<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::BRIEOption(P::new(BRIEOption {
        tp: BRIEOptionType::CSVHeader,
        uint_value: *p.peek::<u64>(b + 2)?,
        ..Default::default()
    })))
}

/// `BRIEOption: checksum EqOpt Boolean`
#[inline(always)]
fn r807<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut value = 0;
    if *p.peek::<bool>(b + 2)? {
        value = 1;
    }
    Ok(Val::BRIEOption(P::new(BRIEOption {
        tp: BRIEOptionType::Checksum,
        uint_value: value,
        ..Default::default()
    })))
}

/// `BRIEOption: checksum EqOpt OptionLevel`
#[inline(always)]
fn r808<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::BRIEOption(P::new(BRIEOption {
        tp: BRIEOptionType::Checksum,
        uint_value: ((*p.peek::<BRIEOptionLevel>(b + 2)?) as u64),
        ..Default::default()
    })))
}

/// `BRIEOption: analyze EqOpt Boolean`
#[inline(always)]
fn r809<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut value = 0;
    if *p.peek::<bool>(b + 2)? {
        value = 1;
    }
    Ok(Val::BRIEOption(P::new(BRIEOption {
        tp: BRIEOptionType::Analyze,
        uint_value: value,
        ..Default::default()
    })))
}

/// `BRIEOption: analyze EqOpt OptionLevel`
#[inline(always)]
fn r810<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::BRIEOption(P::new(BRIEOption {
        tp: BRIEOptionType::Analyze,
        uint_value: ((*p.peek::<BRIEOptionLevel>(b + 2)?) as u64),
        ..Default::default()
    })))
}

/// `BRIEOption: fullBackupStorage EqOpt stringLit`
#[inline(always)]
fn r811<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::BRIEOption(P::new(BRIEOption {
        tp: BRIEOptionType::FullBackupStorage,
        str_value: p.ident(b + 2)?,
        ..Default::default()
    })))
}

/// `BRIEOption: restoredTS EqOpt stringLit`
#[inline(always)]
fn r812<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::BRIEOption(P::new(BRIEOption {
        tp: BRIEOptionType::RestoredTS,
        str_value: p.ident(b + 2)?,
        ..Default::default()
    })))
}

/// `BRIEOption: startTS EqOpt stringLit`
#[inline(always)]
fn r813<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::BRIEOption(P::new(BRIEOption {
        tp: BRIEOptionType::StartTS,
        str_value: p.ident(b + 2)?,
        ..Default::default()
    })))
}

/// `BRIEOption: untilTS EqOpt stringLit`
#[inline(always)]
fn r814<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::BRIEOption(P::new(BRIEOption {
        tp: BRIEOptionType::UntilTS,
        str_value: p.ident(b + 2)?,
        ..Default::default()
    })))
}

/// `BRIEOption: gcTTL EqOpt stringLit`
#[inline(always)]
fn r815<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::BRIEOption(P::new(BRIEOption {
        tp: BRIEOptionType::GCTTL,
        str_value: p.ident(b + 2)?,
        ..Default::default()
    })))
}

/// `LengthNum: NUM`
#[inline(always)]
fn r816<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Uint64(get_uint64_from_num(p.raw(b))))
}

/// `Int64Num: NUM`
#[inline(always)]
fn r817<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let (mut v, mut range_err_msg) = get_int64_from_num(p.raw(b));
    if range_err_msg.len() != 0 {
        let e = p.errorf("%s", &[Arg::S(bytes(&range_err_msg))]);
        p.append_error(e);
        return Err(Abort);
    }
    Ok(Val::Int64(v))
}

/// `Boolean: NUM`
#[inline(always)]
fn r819<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let (mut v, mut range_err_msg) = get_int64_from_num(p.raw(b));
    if range_err_msg.len() != 0 {
        let e = p.errorf("%s", &[Arg::S(bytes(&range_err_msg))]);
        p.append_error(e);
        return Err(Abort);
    }
    Ok(Val::Bool(v != 0))
}

/// `OptionLevel: off`
#[inline(always)]
fn r822<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::BRIEOptionLevel(BRIEOptionLevel::Off))
}

/// `OptionLevel: optional`
#[inline(always)]
fn r823<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::BRIEOptionLevel(BRIEOptionLevel::Optional))
}

/// `OptionLevel: required`
#[inline(always)]
fn r824<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::BRIEOptionLevel(BRIEOptionLevel::Required))
}

/// `CancelImportStmt: cancel importKwd job Int64Num`
#[inline(always)]
fn r825<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(ImportIntoActionStmt {
        tp: ImportIntoActionTp::ImportIntoCancel,
        job_id: *p.peek::<i64>(b + 3)?,
        ..Default::default()
    }))))
}

/// `Expression: singleAtIdentifier assignmentEq Expression`
#[inline(always)]
fn r826<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut v = p.ident(b)?;
    v = trim_prefix(&v, "@");
    Ok(Val::Expr(Expr::from(P::new(VariableExpr {
        name: v,
        is_global: false,
        is_system: false,
        value: Some(p.get::<Expr>(b + 2)?),
        ..Default::default()
    }))))
}

/// `Expression: Expression logOr Expression`
#[inline(always)]
fn r827<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Expr(Expr::from(P::new(BinaryOperationExpr {
        op: Op::LogicOr,
        l: p.get::<Expr>(b)?,
        r: p.get::<Expr>(b + 2)?,
        pos: 0,
    }))))
}

/// `Expression: Expression xor Expression`
#[inline(always)]
fn r828<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Expr(Expr::from(P::new(BinaryOperationExpr {
        op: Op::LogicXor,
        l: p.get::<Expr>(b)?,
        r: p.get::<Expr>(b + 2)?,
        pos: 0,
    }))))
}

/// `Expression: Expression logAnd Expression`
#[inline(always)]
fn r829<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Expr(Expr::from(P::new(BinaryOperationExpr {
        op: Op::LogicAnd,
        l: p.get::<Expr>(b)?,
        r: p.get::<Expr>(b + 2)?,
        pos: 0,
    }))))
}

/// `Expression: not Expression`
#[inline(always)]
fn r830<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    match p.get::<Expr>(b + 1)? {
        Expr::ExistsSubquery(mut e) => {
            e.not = !e.not;
            Ok(Val::Expr(Expr::ExistsSubquery(e)))
        }
        v => Ok(Val::Expr(Expr::from(P::new(UnaryOperationExpr {
            op: Op::Not,
            v,
            pos: 0,
        })))),
    }
}

/// `Expression: BoolPri IsOrNotOp trueKwd`
#[inline(always)]
fn r831<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Expr(Expr::from(P::new(IsTruthExpr {
        expr: p.get::<Expr>(b)?,
        not: !*p.peek::<bool>(b + 1)?,
        true_: 1,
        pos: 0,
    }))))
}

/// `Expression: BoolPri IsOrNotOp falseKwd`
#[inline(always)]
fn r832<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Expr(Expr::from(P::new(IsTruthExpr {
        expr: p.get::<Expr>(b)?,
        not: !*p.peek::<bool>(b + 1)?,
        true_: 0,
        pos: 0,
    }))))
}

/// `Expression: BoolPri IsOrNotOp unknown`
#[inline(always)]
fn r833<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Expr(Expr::from(P::new(IsNullExpr {
        expr: p.get::<Expr>(b)?,
        not: !*p.peek::<bool>(b + 1)?,
        pos: 0,
    }))))
}

/// `DefaultOrExpression: defaultKwd`
#[inline(always)]
fn r835<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Expr(Expr::from(P::new(DefaultExpr::default()))))
}

/// `MaxValueOrExpression: maxValue`
#[inline(always)]
fn r837<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Expr(Expr::from(P::new(MaxValueExpr::default()))))
}

/// `FulltextSearchModifierOpt: in natural language mode with query expansion`
#[inline(always)]
fn r841<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Int(16))
}

/// `FulltextSearchModifierOpt: in booleanType mode`
#[inline(always)]
fn r842<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Int(1))
}

/// `ExpressionList: Expression`
#[inline(always)]
fn r848<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::ExprList(vec![p.get::<Expr>(b)?]))
}

/// `ExpressionList: ExpressionList ',' Expression`
#[inline(always)]
fn r849<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::ExprList(pushed(
        p.get::<Vec<Expr>>(b)?,
        p.get::<Expr>(b + 2)?,
    )))
}

/// `ExpressionListOpt: `
#[inline(always)]
fn r854<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::ExprList(Vec::new()))
}

/// `FuncDatetimePrecList: intLit`
#[inline(always)]
fn r858<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut expr = {
        let v = p.take(b);
        p.value_expr(v)?
    };
    Ok(Val::ExprList(vec![Expr::from(expr)]))
}

/// `BoolPri: BoolPri CompareOp PredicateExpr`
#[inline(always)]
fn r860<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Expr(Expr::from(P::new(BinaryOperationExpr {
        op: *p.peek::<Op>(b + 1)?,
        l: p.get::<Expr>(b)?,
        r: p.get::<Expr>(b + 2)?,
        pos: 0,
    }))))
}

/// `BoolPri: BoolPri CompareOp AnyOrAll SubSelect`
#[inline(always)]
fn r861<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut sq = p.get::<P<SubqueryExpr>>(b + 3)?;
    sq.multi_rows = true;
    Ok(Val::Expr(Expr::from(P::new(CompareSubqueryExpr {
        op: *p.peek::<Op>(b + 1)?,
        l: p.get::<Expr>(b)?,
        r: Expr::from(sq),
        all: *p.peek::<bool>(b + 2)?,
        pos: 0,
    }))))
}

/// `BoolPri: BoolPri CompareOp singleAtIdentifier assignmentEq PredicateExpr`
#[inline(always)]
fn r862<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut v = p.ident(b + 2)?;
    v = trim_prefix(&v, "@");
    let mut variable = P::new(VariableExpr {
        name: v,
        is_global: false,
        is_system: false,
        value: Some(p.get::<Expr>(b + 4)?),
        ..Default::default()
    });
    Ok(Val::Expr(Expr::from(P::new(BinaryOperationExpr {
        op: *p.peek::<Op>(b + 1)?,
        l: p.get::<Expr>(b)?,
        r: Expr::from(variable),
        pos: 0,
    }))))
}

/// `CompareOp: ge`
#[inline(always)]
fn r864<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Op(Op::GE))
}

/// `CompareOp: '>'`
#[inline(always)]
fn r865<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Op(Op::GT))
}

/// `CompareOp: le`
#[inline(always)]
fn r866<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Op(Op::LE))
}

/// `CompareOp: '<'`
#[inline(always)]
fn r867<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Op(Op::LT))
}

/// `CompareOp: neq`
#[inline(always)]
fn r868<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Op(Op::NE))
}

/// `CompareOp: eq`
#[inline(always)]
fn r870<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Op(Op::EQ))
}

/// `CompareOp: nulleq`
#[inline(always)]
fn r871<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Op(Op::NullEQ))
}

/// `PredicateExpr: BitExpr InOrNotOp '(' ExpressionList ')'`
#[inline(always)]
fn r887<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Expr(Expr::from(P::new(PatternInExpr {
        expr: p.get::<Expr>(b)?,
        not: !*p.peek::<bool>(b + 1)?,
        list: p.get::<Vec<Expr>>(b + 3)?,
        sel: Default::default(),
        pos: 0,
    }))))
}

/// `PredicateExpr: BitExpr InOrNotOp SubSelect`
#[inline(always)]
fn r888<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut sq = p.get::<P<SubqueryExpr>>(b + 2)?;
    sq.multi_rows = true;
    Ok(Val::Expr(Expr::from(P::new(PatternInExpr {
        expr: p.get::<Expr>(b)?,
        not: !*p.peek::<bool>(b + 1)?,
        sel: Some(Expr::from(sq)),
        list: Default::default(),
        pos: 0,
    }))))
}

/// `PredicateExpr: BitExpr BetweenOrNotOp BitExpr and PredicateExpr`
#[inline(always)]
fn r889<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Expr(Expr::from(P::new(BetweenExpr {
        expr: p.get::<Expr>(b)?,
        left: p.get::<Expr>(b + 2)?,
        right: p.get::<Expr>(b + 4)?,
        not: !*p.peek::<bool>(b + 1)?,
        pos: 0,
    }))))
}

/// `PredicateExpr: BitExpr sounds like BitExpr`
#[inline(always)]
fn r890<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut soundex = CiStr::from_static("SOUNDEX");
    Ok(Val::Expr(Expr::from(P::new(BinaryOperationExpr {
        op: Op::EQ,
        l: Expr::from(P::new(FuncCallExpr {
            fn_name: soundex.clone(),
            args: vec![p.get::<Expr>(b)?],
            ..Default::default()
        })),
        r: Expr::from(P::new(FuncCallExpr {
            fn_name: soundex,
            args: vec![p.get::<Expr>(b + 3)?],
            ..Default::default()
        })),
        pos: 0,
    }))))
}

/// `PredicateExpr: BitExpr LikeOrNotOp SimpleExpr LikeOrIlikeEscapeOpt`
#[inline(always)]
fn r891<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut escape_spec = p.get::<P<LikeEscapeSpec>>(b + 3)?;
    let mut escape = escape_spec.escape.clone();
    let mut explicit = escape_spec.explicit;
    if escape.len() > 1 {
        let e = errs::ERR_WRONG_ARGUMENTS.with(&[Arg::S(bytes("ESCAPE"))]);
        p.append_error(e);
        return Err(Abort);
    }
    let mut escape_char: u8 = Default::default();
    if escape.len() > 0 {
        escape_char = byte_at(&escape, 0);
    }
    Ok(Val::Expr(Expr::from(P::new(PatternLikeOrIlikeExpr {
        expr: Some(p.get::<Expr>(b)?),
        pattern: p.get::<Expr>(b + 2)?,
        not: !*p.peek::<bool>(b + 1)?,
        escape: escape_char,
        escape_explicit: explicit,
        is_like: true,
        pos: 0,
    }))))
}

/// `PredicateExpr: BitExpr IlikeOrNotOp SimpleExpr LikeOrIlikeEscapeOpt`
#[inline(always)]
fn r892<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut escape_spec = p.get::<P<LikeEscapeSpec>>(b + 3)?;
    let mut escape = escape_spec.escape.clone();
    let mut explicit = escape_spec.explicit;
    if escape.len() > 1 {
        let e = errs::ERR_WRONG_ARGUMENTS.with(&[Arg::S(bytes("ESCAPE"))]);
        p.append_error(e);
        return Err(Abort);
    }
    let mut escape_char: u8 = Default::default();
    if escape.len() > 0 {
        escape_char = byte_at(&escape, 0);
    }
    Ok(Val::Expr(Expr::from(P::new(PatternLikeOrIlikeExpr {
        expr: Some(p.get::<Expr>(b)?),
        pattern: p.get::<Expr>(b + 2)?,
        not: !*p.peek::<bool>(b + 1)?,
        escape: escape_char,
        escape_explicit: explicit,
        is_like: false,
        pos: 0,
    }))))
}

/// `PredicateExpr: BitExpr RegexpOrNotOp SimpleExpr`
#[inline(always)]
fn r893<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Expr(Expr::from(P::new(PatternRegexpExpr {
        expr: p.get::<Expr>(b)?,
        pattern: p.get::<Expr>(b + 2)?,
        not: !*p.peek::<bool>(b + 1)?,
        pos: 0,
    }))))
}

/// `PredicateExpr: BitExpr memberof '(' SimpleExpr ')'`
#[inline(always)]
fn r894<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Expr(Expr::from(P::new(FuncCallExpr {
        fn_name: CiStr::from_static("json_memberof"),
        args: vec![p.get::<Expr>(b)?, p.get::<Expr>(b + 3)?],
        ..Default::default()
    }))))
}

/// `LikeOrIlikeEscapeOpt: escape hexLit`
#[inline(always)]
fn r898<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    escape_of(p, b + 1)
}

/// `LikeOrIlikeEscapeOpt: escape bitLit`
#[inline(always)]
fn r899<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    escape_of(p, b + 1)
}

/// `LikeOrIlikeEscapeOpt: `
#[inline(always)]
fn r900<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::LikeEscapeSpec(P::new(LikeEscapeSpec {
        escape: Str::from_static("\\"),
        explicit: false,
    })))
}

/// `LikeOrIlikeEscapeOpt: escape stringLit`
#[inline(always)]
fn r901<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::LikeEscapeSpec(P::new(LikeEscapeSpec {
        escape: p.ident(b + 1)?,
        explicit: true,
    })))
}

/// `Field: '*'`
#[inline(always)]
fn r902<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::SelectField(P::new(SelectField {
        wild_card: Some(P::new(WildCardField::default())),
        ..Default::default()
    })))
}

/// `Field: Identifier '.' '*'`
#[inline(always)]
fn r903<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut wild_card = P::new(WildCardField {
        table: p.ci(b)?,
        ..Default::default()
    });
    Ok(Val::SelectField(P::new(SelectField {
        wild_card: Some(wild_card),
        ..Default::default()
    })))
}

/// `Field: Identifier '.' Identifier '.' '*'`
#[inline(always)]
fn r904<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut wild_card = P::new(WildCardField {
        schema: p.ci(b)?,
        table: p.ci(b + 2)?,
    });
    Ok(Val::SelectField(P::new(SelectField {
        wild_card: Some(wild_card),
        ..Default::default()
    })))
}

/// `Field: Expression FieldAsNameOpt`
#[inline(always)]
fn r905<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut expr = p.get::<Expr>(b)?;
    let mut as_name = p.ident(b + 1)?;
    Ok(Val::SelectField(P::new(SelectField {
        expr: Some(expr),
        as_name: CiStr::new(as_name),
        ..Default::default()
    })))
}

/// `FieldList: Field`
#[inline(always)]
fn r912<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let field = select_field(p, b)?;
    Ok(Val::SelectFieldList(vec![field]))
}

/// `FieldList: FieldList ',' Field`
#[inline(always)]
fn r913<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let field = select_field(p, b + 2)?;
    p.peek_mut::<Vec<SelectField>>(b)?.push(field);
    Ok(p.take(b))
}

/// `GroupByClause: group by ByList WithRollupClause`
#[inline(always)]
fn r916<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::GroupByClause(P::new(GroupByClause {
        items: p.get::<Vec<ByItem>>(b + 2)?,
        rollup: *p.peek::<bool>(b + 3)?,
    })))
}

/// `HavingClause: having Expression`
#[inline(always)]
fn r918<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::HavingClause(P::new(HavingClause {
        expr: p.get::<Expr>(b + 1)?,
    })))
}

/// `AsOfClause: asof timestampType Expression`
#[inline(always)]
fn r921<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::AsOfClause(P::new(AsOfClause {
        ts_expr: p.get::<Expr>(b + 2)?,
    })))
}

/// `IndexName: `
#[inline(always)]
fn r928<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::NullString(P::new(NullString {
        string: Str::new(),
        empty: false,
    })))
}

/// `IndexName: Identifier`
#[inline(always)]
fn r929<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::NullString(P::new(NullString {
        string: Str::new_from(p.ident_ref(b)?),
        empty: p.ident_ref(b)?.len() == 0,
    })))
}

/// `IndexOptionList: IndexOptionList IndexOption`
#[inline(always)]
fn r931<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut yy = Val::None;
    if p.is_nil(b) {
        yy = p.take(b + 1);
    } else {
        let mut opt1 = p.get::<P<IndexOption>>(b)?;
        let mut opt2 = p.get::<P<IndexOption>>(b + 1)?;
        if opt2.comment.len() > 0 {
            opt1.comment = opt2.into_inner().comment;
        } else if opt2.tp != IndexType::Invalid {
            opt1.tp = opt2.tp;
        } else if opt2.key_block_size > 0 {
            opt1.key_block_size = opt2.key_block_size;
        } else if opt2.full_text_parser.is_some() {
            opt1.full_text_parser = opt2.into_inner().full_text_parser;
        } else if opt2.visibility != IndexVisibility::Default {
            opt1.visibility = opt2.visibility;
        } else if opt2.primary_key_tp != PrimaryKeyType::Default {
            opt1.primary_key_tp = opt2.primary_key_tp;
        } else if opt2.add_columnar_replica_on_demand > 0 {
            opt1.add_columnar_replica_on_demand = opt2.add_columnar_replica_on_demand;
        } else if opt2.global {
            opt1.global = true;
        } else if opt2.split_opt.is_some() {
            opt1.split_opt = opt2.into_inner().split_opt;
            opt1.auto_pre_split = false;
        } else if opt2.auto_pre_split {
            if opt1.split_opt.is_none() {
                opt1.auto_pre_split = true;
            }
        } else if opt2.secondary_engine_attr.len() > 0 {
            opt1.secondary_engine_attr = opt2.into_inner().secondary_engine_attr;
        } else if opt2.condition.is_some() {
            opt1.condition = opt2.into_inner().condition;
        }
        yy = Val::IndexOption(opt1);
    }
    Ok(yy)
}

/// `IndexOption: keyBlockSize EqOpt LengthNum`
#[inline(always)]
fn r932<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::IndexOption(P::new(IndexOption {
        key_block_size: *p.peek::<u64>(b + 2)?,
        ..Default::default()
    })))
}

/// `IndexOption: addColumnarReplicaOnDemand`
#[inline(always)]
fn r933<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::IndexOption(P::new(IndexOption {
        add_columnar_replica_on_demand: 1,
        ..Default::default()
    })))
}

/// `IndexOption: IndexType`
#[inline(always)]
fn r934<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::IndexOption(P::new(IndexOption {
        tp: *p.peek::<IndexType>(b)?,
        ..Default::default()
    })))
}

/// `IndexOption: with parser FullTextParserSpec`
#[inline(always)]
fn r935<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::IndexOption(P::new(IndexOption {
        full_text_parser: Some(p.get::<P<FullTextParserSpec>>(b + 2)?),
        ..Default::default()
    })))
}

/// `IndexOption: comment stringLit`
#[inline(always)]
fn r936<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::IndexOption(P::new(IndexOption {
        comment: p.ident(b + 1)?,
        ..Default::default()
    })))
}

/// `IndexOption: IndexInvisible`
#[inline(always)]
fn r937<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::IndexOption(P::new(IndexOption {
        visibility: *p.peek::<IndexVisibility>(b)?,
        ..Default::default()
    })))
}

/// `IndexOption: WithClustered`
#[inline(always)]
fn r938<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::IndexOption(P::new(IndexOption {
        primary_key_tp: *p.peek::<PrimaryKeyType>(b)?,
        ..Default::default()
    })))
}

/// `IndexOption: global`
#[inline(always)]
fn r939<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::IndexOption(P::new(IndexOption {
        global: true,
        ..Default::default()
    })))
}

/// `IndexOption: local`
#[inline(always)]
fn r940<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::IndexOption(P::new(IndexOption {
        global: false,
        ..Default::default()
    })))
}

/// `IndexOption: preSplitRegions EqOpt '(' SplitOption ')'`
#[inline(always)]
fn r941<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::IndexOption(P::new(IndexOption {
        split_opt: Some(p.get::<P<SplitOption>>(b + 3)?),
        ..Default::default()
    })))
}

/// `IndexOption: preSplitRegions EqOpt Int64Num`
#[inline(always)]
fn r942<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::IndexOption(P::new(IndexOption {
        split_opt: Some(P::new(SplitOption {
            num: *p.peek::<i64>(b + 2)?,
            ..Default::default()
        })),
        ..Default::default()
    })))
}

/// `IndexOption: preSplitRegions EqOpt auto`
#[inline(always)]
fn r943<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::IndexOption(P::new(IndexOption {
        auto_pre_split: true,
        ..Default::default()
    })))
}

/// `IndexOption: secondaryEngineAttribute EqOpt stringLit`
#[inline(always)]
fn r944<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::IndexOption(P::new(IndexOption {
        secondary_engine_attr: p.ident(b + 2)?,
        ..Default::default()
    })))
}

/// `IndexOption: where Expression`
#[inline(always)]
fn r945<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::IndexOption(P::new(IndexOption {
        condition: Some(p.get::<Expr>(b + 1)?),
        ..Default::default()
    })))
}

/// `FullTextParserSpec: Identifier FullTextParserParamListOpt`
#[inline(always)]
fn r946<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut parser_name = p.ident(b)?;
    let mut spec = p.get::<P<FullTextParserSpec>>(b + 1)?;
    spec.parser_type = full_text_parser_type(&parser_name);
    if spec.parser_type == FullTextParserType::Invalid {
        spec.parser_name = CiStr::new(parser_name);
    }
    {
        let mut err_msg = spec.validate_params();
        if !err_msg.is_empty() {
            let e = p.errorf("%s", &[Arg::S(bytes(&err_msg))]);
            p.append_error(e);
            return Err(Abort);
        }
    }
    spec.no_backslash_escapes = p.sql_mode().has_no_backslash_escapes_mode();
    Ok(Val::FullTextParserSpec(spec))
}

/// `FullTextParserParamListOpt: `
#[inline(always)]
fn r947<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::FullTextParserSpec(P::new(
        FullTextParserSpec::default(),
    )))
}

/// `FullTextParserParamList: FullTextParserParamList ',' FullTextParserParam`
#[inline(always)]
fn r950<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut params = p.get::<P<FullTextParserSpec>>(b)?;
    let more = p.get::<P<FullTextParserSpec>>(b + 2)?;
    let twice = merge_full_text_parser_params(&mut params, more.into_inner());
    if !twice.is_empty() {
        p.append_error(p.errorf(
            "duplicate fulltext parser parameter %s",
            &[Arg::S(twice.as_bytes())],
        ));
        return Err(Abort);
    }
    Ok(Val::FullTextParserSpec(params))
}

/// `FullTextParserParam: minGram EqOpt LengthNum`
#[inline(always)]
fn r951<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut value = *p.peek::<u64>(b + 2)?;
    Ok(Val::FullTextParserSpec(P::new(FullTextParserSpec {
        ngram: Some(P::new(FullTextNgramParserParams {
            min_gram: Some(value),
            ..Default::default()
        })),
        ..Default::default()
    })))
}

/// `FullTextParserParam: maxGram EqOpt LengthNum`
#[inline(always)]
fn r952<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut value = *p.peek::<u64>(b + 2)?;
    Ok(Val::FullTextParserSpec(P::new(FullTextParserSpec {
        ngram: Some(P::new(FullTextNgramParserParams {
            max_gram: Some(value),
            ..Default::default()
        })),
        ..Default::default()
    })))
}

/// `FullTextParserParam: granularity EqOpt stringLit`
#[inline(always)]
fn r953<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut value = p.ident(b + 2)?;
    Ok(Val::FullTextParserSpec(P::new(FullTextParserSpec {
        ngram: Some(P::new(FullTextNgramParserParams {
            granularity: Some(value),
            ..Default::default()
        })),
        ..Default::default()
    })))
}

/// `FullTextParserParam: lowerCase EqOpt Boolean`
#[inline(always)]
fn r954<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut value = *p.peek::<bool>(b + 2)?;
    Ok(Val::FullTextParserSpec(P::new(FullTextParserSpec {
        ngram: Some(P::new(FullTextNgramParserParams {
            lower_case: Some(value),
            ..Default::default()
        })),
        ..Default::default()
    })))
}

/// `FullTextParserParam: delimiter EqOpt stringLit`
#[inline(always)]
fn r955<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut value = p.ident(b + 2)?;
    Ok(Val::FullTextParserSpec(P::new(FullTextParserSpec {
        path_hierarchy: Some(P::new(FullTextPathHierarchyParserParams {
            delimiter: Some(value),
        })),
        ..Default::default()
    })))
}

/// `IndexNameAndTypeOpt: IndexName`
#[inline(always)]
fn r956<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Any(vec![p.take(b), Val::None]))
}

/// `IndexNameAndTypeOpt: IndexName using IndexTypeName`
#[inline(always)]
fn r957<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Any(vec![p.take(b), p.take(b + 2)]))
}

/// `IndexNameAndTypeOpt: Identifier tp IndexTypeName`
#[inline(always)]
fn r958<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Any(vec![
        Val::NullString(P::new(NullString {
            string: Str::new_from(p.ident_ref(b)?),
            empty: p.ident_ref(b)?.len() == 0,
        })),
        p.take(b + 2),
    ]))
}

/// `IndexTypeName: btree`
#[inline(always)]
fn r963<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::IndexType(IndexType::Btree))
}

/// `IndexTypeName: hash`
#[inline(always)]
fn r964<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::IndexType(IndexType::Hash))
}

/// `IndexTypeName: rtree`
#[inline(always)]
fn r965<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::IndexType(IndexType::Rtree))
}

/// `IndexTypeName: hypo`
#[inline(always)]
fn r966<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::IndexType(IndexType::Hypo))
}

/// `IndexTypeName: hnsw`
#[inline(always)]
fn r967<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::IndexType(IndexType::HNSW))
}

/// `IndexTypeName: inverted`
#[inline(always)]
fn r968<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::IndexType(IndexType::Inverted))
}

/// `IndexInvisible: visible`
#[inline(always)]
fn r969<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::IndexVisibility(IndexVisibility::Visible))
}

/// `IndexInvisible: invisible`
#[inline(always)]
fn r970<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::IndexVisibility(IndexVisibility::Invisible))
}

/// `CallStmt: call ProcedureCall`
#[inline(always)]
fn r1594<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(CallStmt {
        procedure: p.get::<P<FuncCallExpr>>(b + 1)?,
        text: Text::default(),
    }))))
}

/// `ProcedureCall: ProcedureIdentifier`
#[inline(always)]
fn r1595<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Expr(Expr::from(P::new(FuncCallExpr {
        tp: FuncCallExprType::Generic,
        fn_name: p.ci(b)?,
        args: Vec::new(),
        ..Default::default()
    }))))
}

/// `ProcedureCall: Identifier '.' Identifier`
#[inline(always)]
fn r1596<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Expr(Expr::from(P::new(FuncCallExpr {
        tp: FuncCallExprType::Generic,
        schema: p.ci(b)?,
        fn_name: p.ci(b + 2)?,
        args: Vec::new(),
        ..Default::default()
    }))))
}

/// `ProcedureCall: ProcedureIdentifier '(' ExpressionListOpt ')'`
#[inline(always)]
fn r1597<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Expr(Expr::from(P::new(FuncCallExpr {
        tp: FuncCallExprType::Generic,
        fn_name: p.ci(b)?,
        args: p.get::<Vec<Expr>>(b + 2)?,
        ..Default::default()
    }))))
}

/// `ProcedureCall: Identifier '.' Identifier '(' ExpressionListOpt ')'`
#[inline(always)]
fn r1598<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Expr(Expr::from(P::new(FuncCallExpr {
        tp: FuncCallExprType::Generic,
        schema: p.ci(b)?,
        fn_name: p.ci(b + 2)?,
        args: p.get::<Vec<Expr>>(b + 4)?,
        ..Default::default()
    }))))
}

/// `InsertIntoStmt: insert TableOptimizerHintsOpt PriorityOpt IgnoreOptional IntoOpt TableName PartitionNameListOpt InsertValues OnDuplicateKeyUpdate ReturningClause`
#[inline(always)]
fn r1611<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut x = p.get::<P<InsertStmt>>(b + 7)?;
    x.priority = *p.peek::<PriorityEnum>(b + 2)?;
    x.ignore_err = *p.peek::<bool>(b + 3)?;
    let mut ts = P::new(TableSource {
        source: ResultSet::from(p.get::<P<TableName>>(b + 5)?),
        as_name: Default::default(),
        lateral: Default::default(),
        column_names: Default::default(),
    });
    x.table = Some(P::new(TableRefsClause {
        table_refs: Some(P::new(Join {
            left: Some(ResultSet::from(ts)),
            ..Default::default()
        })),
    }));
    if !p.is_nil(b + 8) {
        x.on_duplicate = p.get::<Vec<Assignment>>(b + 8)?;
    }
    if !p.is_nil(b + 1) {
        x.table_hints = p.get::<Vec<TableOptimizerHint>>(b + 1)?;
    }
    x.partition_names = p.get::<Vec<CiStr>>(b + 6)?;
    if !p.is_nil(b + 9) {
        x.returning = p.get::<Vec<SelectField>>(b + 9)?;
    }
    Ok(Val::Stmt(Stmt::from(x)))
}

/// `InsertValues: '(' ColumnNameListOpt ')' ValueSym ValuesList InsertRowAliasOpt`
#[inline(always)]
fn r1614<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut x = P::new(InsertStmt {
        no_columns: p.peek::<Vec<ColumnName>>(b + 1)?.is_empty(),
        columns: p.get::<Vec<ColumnName>>(b + 1)?,
        lists: p.get::<Vec<Vec<Expr>>>(b + 4)?,
        ..Default::default()
    });
    if !p.is_nil(b + 5) {
        let mut alias = p.get::<P<InsertRowAlias>>(b + 5)?;
        x.row_alias = alias.row_alias.clone();
        x.column_aliases = alias.into_inner().column_aliases;
    }
    Ok(Val::InsertStmt(x))
}

/// `InsertValues: '(' ColumnNameListOpt ')' SetOprStmt`
#[inline(always)]
fn r1615<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::InsertStmt(P::new(InsertStmt {
        no_columns: p.peek::<Vec<ColumnName>>(b + 1)?.is_empty(),
        columns: p.get::<Vec<ColumnName>>(b + 1)?,
        select: Some(p.get::<ResultSet>(b + 3)?),
        ..Default::default()
    })))
}

/// `InsertValues: '(' ColumnNameListOpt ')' SubSelect`
#[inline(always)]
fn r1618<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut sel: Option<ResultSet> = Default::default();
    match p.get::<P<SubqueryExpr>>(b + 3)?.into_inner().query {
        ResultSet::Select(mut x) => {
            x.is_in_braces = true;
            sel = Some(ResultSet::from(x));
        }
        ResultSet::SetOpr(mut x) => {
            x.is_in_braces = true;
            sel = Some(ResultSet::from(x));
        }
        _ => {}
    }
    Ok(Val::InsertStmt(P::new(InsertStmt {
        no_columns: p.peek::<Vec<ColumnName>>(b + 1)?.is_empty(),
        columns: p.get::<Vec<ColumnName>>(b + 1)?,
        select: sel,
        ..Default::default()
    })))
}

/// `InsertValues: ValueSym ValuesList InsertRowAliasOpt`
#[inline(always)]
fn r1619<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut x = P::new(InsertStmt {
        lists: p.get::<Vec<Vec<Expr>>>(b + 1)?,
        ..Default::default()
    });
    if !p.is_nil(b + 2) {
        let mut alias = p.get::<P<InsertRowAlias>>(b + 2)?;
        x.row_alias = alias.row_alias.clone();
        x.column_aliases = alias.into_inner().column_aliases;
    }
    Ok(Val::InsertStmt(x))
}

/// `InsertValues: SetOprStmt`
#[inline(always)]
fn r1620<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::InsertStmt(P::new(InsertStmt {
        select: Some(p.get::<ResultSet>(b)?),
        ..Default::default()
    })))
}

/// `InsertValues: SubSelect`
#[inline(always)]
fn r1623<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut sel: Option<ResultSet> = Default::default();
    match p.get::<P<SubqueryExpr>>(b)?.into_inner().query {
        ResultSet::Select(mut x) => {
            x.is_in_braces = true;
            sel = Some(ResultSet::from(x));
        }
        ResultSet::SetOpr(mut x) => {
            x.is_in_braces = true;
            sel = Some(ResultSet::from(x));
        }
        _ => {}
    }
    Ok(Val::InsertStmt(P::new(InsertStmt {
        select: sel,
        ..Default::default()
    })))
}

/// `InsertValues: set ColumnSetValueList InsertRowAliasOpt`
#[inline(always)]
fn r1624<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut x = p.get::<P<InsertStmt>>(b + 1)?;
    if !p.is_nil(b + 2) {
        let mut alias = p.get::<P<InsertRowAlias>>(b + 2)?;
        x.row_alias = alias.row_alias.clone();
        x.column_aliases = alias.into_inner().column_aliases;
    }
    Ok(Val::InsertStmt(x))
}

/// `ValuesList: RowValue`
#[inline(always)]
fn r1627<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::ExprListList(vec![p.get::<Vec<Expr>>(b)?]))
}

/// `ValuesList: ValuesList ',' RowValue`
#[inline(always)]
fn r1628<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::ExprListList(pushed(
        p.get::<Vec<Vec<Expr>>>(b)?,
        p.get::<Vec<Expr>>(b + 2)?,
    )))
}

/// `ColumnSetValueList: ColumnName EqOrAssignmentEq ExprOrDefault`
#[inline(always)]
fn r1636<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::InsertStmt(P::new(InsertStmt {
        columns: vec![p.get::<P<ColumnName>>(b)?.into_inner()],
        lists: vec![vec![p.get::<Expr>(b + 2)?]],
        setlist: true,
        ..Default::default()
    })))
}

/// `ColumnSetValueList: ColumnSetValueList ',' ColumnName EqOrAssignmentEq ExprOrDefault`
#[inline(always)]
fn r1637<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut ins = p.get::<P<InsertStmt>>(b)?;
    ins.columns
        .push(p.get::<P<ColumnName>>(b + 2)?.into_inner());
    nn!(item_mut(&mut ins.lists, 0)).push(p.get::<Expr>(b + 4)?);
    Ok(Val::InsertStmt(ins))
}

/// `InsertRowAliasOpt: as Identifier`
#[inline(always)]
fn r1639<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::InsertRowAlias(P::new(InsertRowAlias {
        row_alias: p.ci(b + 1)?,
        ..Default::default()
    })))
}

/// `InsertRowAliasOpt: as Identifier '(' IdentList ')'`
#[inline(always)]
fn r1640<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::InsertRowAlias(P::new(InsertRowAlias {
        row_alias: p.ci(b + 1)?,
        column_aliases: p.get::<Vec<CiStr>>(b + 3)?,
    })))
}

/// `OnDuplicateKeyUpdate: on duplicate key update AssignmentList`
#[inline(always)]
fn r1642<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(p.take(b + 4))
}

/// `ReplaceIntoStmt: replace TableOptimizerHintsOpt PriorityOpt IntoOpt TableName PartitionNameListOpt InsertValues`
#[inline(always)]
fn r1645<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut x = p.get::<P<InsertStmt>>(b + 6)?;
    if !x.row_alias.o().is_empty() || x.column_aliases.len() > 0 {
        let e = errs::ERR_SYNTAX.plain();
        p.append_error(e);
        return Err(Abort);
    }
    if !p.is_nil(b + 1) {
        x.table_hints = p.get::<Vec<TableOptimizerHint>>(b + 1)?;
    }
    x.is_replace = true;
    x.priority = *p.peek::<PriorityEnum>(b + 2)?;
    let mut ts = P::new(TableSource {
        source: ResultSet::from(p.get::<P<TableName>>(b + 4)?),
        as_name: Default::default(),
        lateral: Default::default(),
        column_names: Default::default(),
    });
    x.table = Some(P::new(TableRefsClause {
        table_refs: Some(P::new(Join {
            left: Some(ResultSet::from(ts)),
            ..Default::default()
        })),
    }));
    x.partition_names = p.get::<Vec<CiStr>>(b + 5)?;
    Ok(Val::Stmt(Stmt::from(x)))
}

/// `Literal: falseKwd`
#[inline(always)]
fn r1646<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut yy = Val::None;
    yy = Val::Expr(Expr::from({
        let v = Val::Bool(false);
        p.value_expr(v)?
    }));
    Ok(yy)
}

/// `Literal: null`
#[inline(always)]
fn r1647<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut yy = Val::None;
    yy = Val::Expr(Expr::from({
        let v = Val::None;
        p.value_expr(v)?
    }));
    Ok(yy)
}

/// `Literal: trueKwd`
#[inline(always)]
fn r1648<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut yy = Val::None;
    yy = Val::Expr(Expr::from({
        let v = Val::Bool(true);
        p.value_expr(v)?
    }));
    Ok(yy)
}

/// `Literal: floatLit`
#[inline(always)]
fn r1649<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut yy = Val::None;
    yy = Val::Expr(Expr::from({
        let v = p.take(b);
        p.value_expr(v)?
    }));
    Ok(yy)
}

/// `Literal: underscoreCS stringLit`
#[inline(always)]
fn r1653<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut co = match charset::default_collation_legacy(p.ident_ref(b)?) {
        Ok(v) => v,
        Err(err) => {
            let e = errs::AST_ERR_UNKNOWN_CHARACTER_SET.format(
                "Unsupported character introducer: '%-.64s'",
                &[Arg::S(bytes(p.ident_ref(b)?))],
            );
            p.append_error(e);
            return Err(Abort);
        }
    };
    let mut expr = {
        let v = Val::Str(p.ident(b + 1)?);
        value_expr_with(v, p.ident_ref(b)?, &co)?
    };
    let mut tp = expr.field_type_mut();
    tp.set_charset(p.ident_ref(b)?);
    tp.set_collate(&co);
    tp.add_flag(mysql::UNDER_SCORE_CHARSET_FLAG);
    if same(&tp.get_collate(), "binary") {
        tp.add_flag(mysql::BINARY_FLAG);
    }
    Ok(Val::Expr(Expr::from(expr)))
}

/// `Literal: underscoreCS hexLit`
#[inline(always)]
fn r1656<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut co = match charset::default_collation_legacy(p.ident_ref(b)?) {
        Ok(v) => v,
        Err(err) => {
            let e = errs::AST_ERR_UNKNOWN_CHARACTER_SET.format(
                "Unsupported character introducer: '%-.64s'",
                &[Arg::S(bytes(p.ident_ref(b)?))],
            );
            p.append_error(e);
            return Err(Abort);
        }
    };
    let mut expr = {
        let v = p.take(b + 1);
        value_expr_with(v, p.ident_ref(b)?, &co)?
    };
    let mut tp = expr.field_type_mut();
    tp.set_charset(p.ident_ref(b)?);
    tp.set_collate(&co);
    tp.add_flag(mysql::UNDER_SCORE_CHARSET_FLAG);
    if same(&tp.get_collate(), "binary") {
        tp.add_flag(mysql::BINARY_FLAG);
    }
    Ok(Val::Expr(Expr::from(expr)))
}

/// `StringLiteral: stringLit`
#[inline(always)]
fn r1658<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut expr = {
        let v = Val::Str(p.ident(b)?);
        p.value_expr(v)?
    };
    Ok(Val::Expr(Expr::from(expr)))
}

/// `StringLiteral: StringLiteral stringLit`
#[inline(always)]
fn r1659<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut val_expr = p.get::<ValueExpr>(b)?;
    let mut str_lit = Str::new_from(val_expr.get_string());
    let mut expr = {
        let v = Val::Str(concat(&[bytes(&str_lit), bytes(p.ident_ref(b + 1)?)]));
        p.value_expr(v)?
    };
    if val_expr.projection_offset() >= 0 {
        let n = val_expr.projection_offset();
        expr.set_projection_offset(n);
    } else {
        expr.set_projection_offset((str_lit.len() as i64));
    }
    Ok(Val::Expr(Expr::from(expr)))
}

/// `AlterOrderList: AlterOrderItem`
#[inline(always)]
fn r1660<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::AlterOrderItemList(vec![
        p.get::<P<AlterOrderItem>>(b)?.into_inner(),
    ]))
}

/// `AlterOrderList: AlterOrderList ',' AlterOrderItem`
#[inline(always)]
fn r1661<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::AlterOrderItemList(pushed(
        p.get::<Vec<AlterOrderItem>>(b)?,
        p.get::<P<AlterOrderItem>>(b + 2)?.into_inner(),
    )))
}

/// `AlterOrderItem: ColumnName OptOrder`
#[inline(always)]
fn r1662<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::AlterOrderItem(P::new(AlterOrderItem {
        column: p.get::<P<ColumnName>>(b)?,
        desc: *p.peek::<bool>(b + 1)?,
    })))
}

/// `OrderBy: order by ByList`
#[inline(always)]
fn r1663<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::OrderByClause(P::new(OrderByClause {
        items: p.get::<Vec<ByItem>>(b + 2)?,
        ..Default::default()
    })))
}

/// `ByList: ByItem`
#[inline(always)]
fn r1664<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::ByItemList(vec![p.get::<P<ByItem>>(b)?.into_inner()]))
}

/// `ByList: ByList ',' ByItem`
#[inline(always)]
fn r1665<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::ByItemList(pushed(
        p.get::<Vec<ByItem>>(b)?,
        p.get::<P<ByItem>>(b + 2)?.into_inner(),
    )))
}

/// `ByItem: Expression`
#[inline(always)]
fn r1666<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::ByItem(P::new(ByItem {
        expr: position(p.get(b)?),
        desc: false,
        null_order: true,
    })))
}

/// `ByItem: Expression Order`
#[inline(always)]
fn r1667<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::ByItem(P::new(ByItem {
        expr: position(p.get(b)?),
        desc: p.get(b + 1)?,
        null_order: false,
    })))
}

/// `BitExpr: BitExpr '|' BitExpr`
#[inline(always)]
fn r1675<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Expr(Expr::from(P::new(BinaryOperationExpr {
        op: Op::Or,
        l: p.get::<Expr>(b)?,
        r: p.get::<Expr>(b + 2)?,
        pos: 0,
    }))))
}

/// `BitExpr: BitExpr '&' BitExpr`
#[inline(always)]
fn r1676<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Expr(Expr::from(P::new(BinaryOperationExpr {
        op: Op::And,
        l: p.get::<Expr>(b)?,
        r: p.get::<Expr>(b + 2)?,
        pos: 0,
    }))))
}

/// `BitExpr: BitExpr lsh BitExpr`
#[inline(always)]
fn r1677<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Expr(Expr::from(P::new(BinaryOperationExpr {
        op: Op::LeftShift,
        l: p.get::<Expr>(b)?,
        r: p.get::<Expr>(b + 2)?,
        pos: 0,
    }))))
}

/// `BitExpr: BitExpr rsh BitExpr`
#[inline(always)]
fn r1678<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Expr(Expr::from(P::new(BinaryOperationExpr {
        op: Op::RightShift,
        l: p.get::<Expr>(b)?,
        r: p.get::<Expr>(b + 2)?,
        pos: 0,
    }))))
}

/// `BitExpr: BitExpr '+' BitExpr`
#[inline(always)]
fn r1679<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Expr(Expr::from(P::new(BinaryOperationExpr {
        op: Op::Plus,
        l: p.get::<Expr>(b)?,
        r: p.get::<Expr>(b + 2)?,
        pos: 0,
    }))))
}

/// `BitExpr: BitExpr '-' BitExpr`
#[inline(always)]
fn r1680<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Expr(Expr::from(P::new(BinaryOperationExpr {
        op: Op::Minus,
        l: p.get::<Expr>(b)?,
        r: p.get::<Expr>(b + 2)?,
        pos: 0,
    }))))
}

/// `BitExpr: BitExpr '+' interval Expression TimeUnit`
#[inline(always)]
fn r1681<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Expr(Expr::from(P::new(FuncCallExpr {
        fn_name: CiStr::from_static("DATE_ADD"),
        args: vec![
            p.get::<Expr>(b)?,
            p.get::<Expr>(b + 3)?,
            Expr::from(P::new(TimeUnitExpr {
                unit: *p.peek::<TimeUnitType>(b + 4)?,
                ..Default::default()
            })),
        ],
        ..Default::default()
    }))))
}

/// `BitExpr: BitExpr '-' interval Expression TimeUnit`
#[inline(always)]
fn r1682<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Expr(Expr::from(P::new(FuncCallExpr {
        fn_name: CiStr::from_static("DATE_SUB"),
        args: vec![
            p.get::<Expr>(b)?,
            p.get::<Expr>(b + 3)?,
            Expr::from(P::new(TimeUnitExpr {
                unit: *p.peek::<TimeUnitType>(b + 4)?,
                ..Default::default()
            })),
        ],
        ..Default::default()
    }))))
}

/// `BitExpr: interval Expression TimeUnit '+' BitExpr`
#[inline(always)]
fn r1683<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Expr(Expr::from(P::new(FuncCallExpr {
        fn_name: CiStr::from_static("DATE_ADD"),
        args: vec![
            p.get::<Expr>(b + 4)?,
            p.get::<Expr>(b + 1)?,
            Expr::from(P::new(TimeUnitExpr {
                unit: *p.peek::<TimeUnitType>(b + 2)?,
                ..Default::default()
            })),
        ],
        ..Default::default()
    }))))
}

/// `BitExpr: BitExpr '*' BitExpr`
#[inline(always)]
fn r1684<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Expr(Expr::from(P::new(BinaryOperationExpr {
        op: Op::Mul,
        l: p.get::<Expr>(b)?,
        r: p.get::<Expr>(b + 2)?,
        pos: 0,
    }))))
}

/// `BitExpr: BitExpr '/' BitExpr`
#[inline(always)]
fn r1685<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Expr(Expr::from(P::new(BinaryOperationExpr {
        op: Op::Div,
        l: p.get::<Expr>(b)?,
        r: p.get::<Expr>(b + 2)?,
        pos: 0,
    }))))
}

/// `BitExpr: BitExpr '%' BitExpr`
#[inline(always)]
fn r1686<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Expr(Expr::from(P::new(BinaryOperationExpr {
        op: Op::Mod,
        l: p.get::<Expr>(b)?,
        r: p.get::<Expr>(b + 2)?,
        pos: 0,
    }))))
}

/// `BitExpr: BitExpr div BitExpr`
#[inline(always)]
fn r1687<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Expr(Expr::from(P::new(BinaryOperationExpr {
        op: Op::IntDiv,
        l: p.get::<Expr>(b)?,
        r: p.get::<Expr>(b + 2)?,
        pos: 0,
    }))))
}

/// `BitExpr: BitExpr '^' BitExpr`
#[inline(always)]
fn r1689<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Expr(Expr::from(P::new(BinaryOperationExpr {
        op: Op::Xor,
        l: p.get::<Expr>(b)?,
        r: p.get::<Expr>(b + 2)?,
        pos: 0,
    }))))
}

/// `SimpleIdent: Identifier`
#[inline(always)]
fn r1691<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Expr(Expr::from(P::new(ColumnNameExpr {
        name: P::new(ColumnName {
            name: p.ci(b)?,
            ..Default::default()
        }),
        pos: 0,
    }))))
}

/// `SimpleIdent: Identifier '.' Identifier`
#[inline(always)]
fn r1692<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Expr(Expr::from(P::new(ColumnNameExpr {
        name: P::new(ColumnName {
            table: p.ci(b)?,
            name: p.ci(b + 2)?,
            ..Default::default()
        }),
        pos: 0,
    }))))
}

/// `SimpleIdent: Identifier '.' Identifier '.' Identifier`
#[inline(always)]
fn r1693<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Expr(Expr::from(P::new(ColumnNameExpr {
        name: P::new(ColumnName {
            schema: p.ci(b)?,
            table: p.ci(b + 2)?,
            name: p.ci(b + 4)?,
        }),
        pos: 0,
    }))))
}

/// `SimpleExpr: match '(' ColumnNameList ')' against '(' BitExpr FulltextSearchModifierOpt ')'`
#[inline(always)]
fn r1695<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Expr(Expr::from(P::new(MatchAgainst {
        column_names: p.get::<Vec<ColumnName>>(b + 2)?,
        against: p.get::<Expr>(b + 6)?,
        modifier: FulltextSearchModifier((*p.peek::<i64>(b + 7)?) as u64),
        pos: 0,
    }))))
}

/// `SimpleExpr: match ColumnNameList against '(' BitExpr FulltextSearchModifierOpt ')'`
#[inline(always)]
fn r1696<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Expr(Expr::from(P::new(MatchAgainst {
        column_names: p.get::<Vec<ColumnName>>(b + 1)?,
        against: p.get::<Expr>(b + 4)?,
        modifier: FulltextSearchModifier((*p.peek::<i64>(b + 5)?) as u64),
        pos: 0,
    }))))
}

/// `SimpleExpr: SimpleExpr collate CollationName`
#[inline(always)]
fn r1700<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Expr(Expr::from(P::new(SetCollationExpr {
        expr: p.get::<Expr>(b)?,
        collate: p.ident(b + 2)?,
        pos: 0,
    }))))
}

/// `SimpleExpr: paramMarker`
#[inline(always)]
fn r1703<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Expr(Expr::from(ParamMarkerExpr::new(
        p.start_offset(b),
    ))))
}

/// `SimpleExpr: '!' SimpleExpr`
#[inline(always)]
fn r1706<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Expr(Expr::from(P::new(UnaryOperationExpr {
        op: Op::Not2,
        v: p.get::<Expr>(b + 1)?,
        pos: 0,
    }))))
}

/// `SimpleExpr: '~' SimpleExpr`
#[inline(always)]
fn r1707<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Expr(Expr::from(P::new(UnaryOperationExpr {
        op: Op::BitNeg,
        v: p.get::<Expr>(b + 1)?,
        pos: 0,
    }))))
}

/// `SimpleExpr: '-' SimpleExpr`
#[inline(always)]
fn r1708<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Expr(Expr::from(P::new(UnaryOperationExpr {
        op: Op::Minus,
        v: p.get::<Expr>(b + 1)?,
        pos: 0,
    }))))
}

/// `SimpleExpr: '+' SimpleExpr`
#[inline(always)]
fn r1709<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Expr(Expr::from(P::new(UnaryOperationExpr {
        op: Op::Plus,
        v: p.get::<Expr>(b + 1)?,
        pos: 0,
    }))))
}

/// `SimpleExpr: SimpleExpr pipes SimpleExpr`
#[inline(always)]
fn r1710<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Expr(Expr::from(P::new(FuncCallExpr {
        fn_name: CiStr::from_static("concat"),
        args: vec![p.get::<Expr>(b)?, p.get::<Expr>(b + 2)?],
        ..Default::default()
    }))))
}

/// `SimpleExpr: '(' Expression ')'`
#[inline(always)]
fn r1713<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut start_offset = p.start_offset(b + 1);
    let mut end_offset = p.end_offset(b + 2);
    let mut expr = p.get::<Expr>(b + 1)?;
    Ok(Val::Expr(Expr::from(P::new(ParenthesesExpr {
        expr: expr,
        pos: 0,
    }))))
}

/// `SimpleExpr: '(' ExpressionList ',' Expression ')'`
#[inline(always)]
fn r1714<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut values = pushed(p.get::<Vec<Expr>>(b + 1)?, p.get::<Expr>(b + 3)?);
    Ok(Val::Expr(Expr::from(P::new(RowExpr {
        values: values,
        ..Default::default()
    }))))
}

/// `SimpleExpr: row '(' ExpressionList ',' Expression ')'`
#[inline(always)]
fn r1715<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut values = pushed(p.get::<Vec<Expr>>(b + 2)?, p.get::<Expr>(b + 4)?);
    Ok(Val::Expr(Expr::from(P::new(RowExpr {
        values: values,
        ..Default::default()
    }))))
}

/// `SimpleExpr: exists SubSelect`
#[inline(always)]
fn r1716<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut sq = p.get::<P<SubqueryExpr>>(b + 1)?;
    sq.exists = true;
    Ok(Val::Expr(Expr::from(P::new(ExistsSubqueryExpr {
        sel: Expr::from(sq),
        not: Default::default(),
        pos: 0,
    }))))
}

/// `SimpleExpr: '{' Identifier Expression '}'`
#[inline(always)]
fn r1717<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    // The syntax of ODBC: dates and times.
    let name = match p.ident_ref(b + 1)? {
        b"d" => "'tidb`.(dateliteral",
        b"t" => "'tidb`.(timeliteral",
        b"ts" => "'tidb`.(timestampliteral",
        _ => return Ok(p.take(b + 2)),
    };
    let mut e = p.get::<Expr>(b + 2)?;
    if let Expr::Value(v) = &mut e {
        let tp = v.field_type_mut();
        tp.set_charset("");
        tp.set_collate("");
    }
    Ok(Val::Expr(Expr::from(P::new(FuncCallExpr {
        fn_name: CiStr::from_static(name),
        args: vec![e],
        ..Default::default()
    }))))
}

/// `SimpleExpr: binaryType SimpleExpr`
#[inline(always)]
fn r1718<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut tp = P::new(FieldType::new(mysql::TYPE_STRING));
    tp.set_charset("binary");
    tp.set_collate("binary");
    tp.add_flag(mysql::BINARY_FLAG);
    Ok(Val::Expr(Expr::from(P::new(FuncCastExpr {
        expr: p.get::<Expr>(b + 1)?,
        tp: Some(tp),
        function_type: CastFunctionType::BinaryOperator,
        explicit_char_set: Default::default(),
        pos: 0,
    }))))
}

/// `SimpleExpr: builtinCast '(' Expression as CastType ArrayKwdOpt ')'`
#[inline(always)]
fn r1719<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut tp = p.get_opt::<P<FieldType>>(b + 4)?;
    let (mut default_flen, mut default_decimal) =
        default_length_for_cast(nn!(tp.as_ref()).get_type());
    if nn!(tp.as_ref()).get_flen() == -1 {
        nn!(tp.as_mut()).set_flen(default_flen);
    }
    if nn!(tp.as_ref()).get_decimal() == -1 {
        nn!(tp.as_mut()).set_decimal(default_decimal);
    }
    let mut is_array = *p.peek::<bool>(b + 5)?;
    nn!(tp.as_mut()).set_array(is_array);
    let mut explicit_charset = p.explicit_charset;
    if is_array && !explicit_charset && !same(&nn!(tp.as_ref()).get_charset(), "binary") {
        nn!(tp.as_mut()).set_charset("utf8mb4");
        nn!(tp.as_mut()).set_collate("utf8mb4_bin");
    }
    p.explicit_charset = false;
    Ok(Val::Expr(Expr::from(P::new(FuncCastExpr {
        expr: p.get::<Expr>(b + 2)?,
        tp: tp,
        function_type: CastFunctionType::Function,
        explicit_char_set: explicit_charset,
        pos: 0,
    }))))
}

/// `SimpleExpr: jsonSumCrc32 '(' Expression as CastType array ')'`
#[inline(always)]
fn r1720<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut tp = p.get_opt::<P<FieldType>>(b + 4)?;
    let (mut default_flen, mut default_decimal) =
        default_length_for_cast(nn!(tp.as_ref()).get_type());
    if nn!(tp.as_ref()).get_flen() == -1 {
        nn!(tp.as_mut()).set_flen(default_flen);
    }
    if nn!(tp.as_ref()).get_decimal() == -1 {
        nn!(tp.as_mut()).set_decimal(default_decimal);
    }
    nn!(tp.as_mut()).set_array(true);
    let mut explicit_charset = p.explicit_charset;
    if !explicit_charset && !same(&nn!(tp.as_ref()).get_charset(), "binary") {
        nn!(tp.as_mut()).set_charset("utf8mb4");
        nn!(tp.as_mut()).set_collate("utf8mb4_bin");
    }
    p.explicit_charset = false;
    Ok(Val::Expr(Expr::from(P::new(JSONSumCrc32Expr {
        expr: p.get::<Expr>(b + 2)?,
        tp: tp,
        explicit_char_set: explicit_charset,
        pos: 0,
    }))))
}

/// `SimpleExpr: caseKwd ExpressionOpt WhenClauseList ElseOpt end`
#[inline(always)]
fn r1721<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut x = P::new(CaseExpr {
        when_clauses: p.get::<Vec<WhenClause>>(b + 2)?,
        ..Default::default()
    });
    if !p.is_nil(b + 1) {
        x.value = p.get_opt::<Expr>(b + 1)?;
    }
    if !p.is_nil(b + 3) {
        x.else_clause = Some(p.get::<Expr>(b + 3)?);
    }
    Ok(Val::Expr(Expr::from(x)))
}

/// `SimpleExpr: convert '(' Expression ',' CastType ')'`
#[inline(always)]
fn r1722<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut tp = p.get_opt::<P<FieldType>>(b + 4)?;
    let (mut default_flen, mut default_decimal) =
        default_length_for_cast(nn!(tp.as_ref()).get_type());
    if nn!(tp.as_ref()).get_flen() == -1 {
        nn!(tp.as_mut()).set_flen(default_flen);
    }
    if nn!(tp.as_ref()).get_decimal() == -1 {
        nn!(tp.as_mut()).set_decimal(default_decimal);
    }
    let mut explicit_charset = p.explicit_charset;
    p.explicit_charset = false;
    Ok(Val::Expr(Expr::from(P::new(FuncCastExpr {
        expr: p.get::<Expr>(b + 2)?,
        tp: tp,
        function_type: CastFunctionType::ConvertFunction,
        explicit_char_set: explicit_charset,
        pos: 0,
    }))))
}

/// `SimpleExpr: convert '(' Expression using CharsetName ')'`
#[inline(always)]
fn r1723<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut charset1 = {
        let v = Val::Str(p.ident(b + 4)?);
        value_expr_with(v, "", "")?
    };
    Ok(Val::Expr(Expr::from(P::new(FuncCallExpr {
        fn_name: p.ci(b)?,
        args: vec![p.get::<Expr>(b + 2)?, Expr::from(charset1)],
        ..Default::default()
    }))))
}

/// `SimpleExpr: defaultKwd '(' SimpleIdent ')'`
#[inline(always)]
fn r1724<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Expr(Expr::from(P::new(DefaultExpr {
        name: Some(p.get::<P<ColumnNameExpr>>(b + 2)?.into_inner().name),
        ..Default::default()
    }))))
}

/// `SimpleExpr: values '(' SimpleIdent ')'`
#[inline(always)]
fn r1725<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Expr(Expr::from(P::new(ValuesExpr {
        column: p.get::<P<ColumnNameExpr>>(b + 2)?,
        pos: 0,
    }))))
}

/// `SimpleExpr: SimpleIdent jss stringLit`
#[inline(always)]
fn r1726<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut expr = {
        let v = Val::Str(p.ident(b + 2)?);
        p.value_expr(v)?
    };
    Ok(Val::Expr(Expr::from(P::new(FuncCallExpr {
        fn_name: CiStr::from_static("json_extract"),
        args: vec![p.get::<Expr>(b)?, Expr::from(expr)],
        ..Default::default()
    }))))
}

/// `SimpleExpr: SimpleIdent juss stringLit`
#[inline(always)]
fn r1727<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut expr = {
        let v = Val::Str(p.ident(b + 2)?);
        p.value_expr(v)?
    };
    let mut extract = P::new(FuncCallExpr {
        fn_name: CiStr::from_static("json_extract"),
        args: vec![p.get::<Expr>(b)?, Expr::from(expr)],
        ..Default::default()
    });
    Ok(Val::Expr(Expr::from(P::new(FuncCallExpr {
        fn_name: CiStr::from_static("json_unquote"),
        args: vec![Expr::from(extract)],
        ..Default::default()
    }))))
}

/// `FunctionCallKeyword: interval '(' Expression ',' Expression ')'`
#[inline(always)]
fn r1802<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Expr(Expr::from(P::new(FuncCallExpr {
        fn_name: CiStr::from_static("interval"),
        args: vec![p.get::<Expr>(b + 2)?, p.get::<Expr>(b + 4)?],
        ..Default::default()
    }))))
}

/// `FunctionCallKeyword: interval '(' Expression ',' Expression ',' ExpressionList ')'`
#[inline(always)]
fn r1803<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Expr(Expr::from(P::new(FuncCallExpr {
        fn_name: CiStr::from_static("interval"),
        args: extended(
            vec![p.get::<Expr>(b + 2)?, p.get::<Expr>(b + 4)?],
            p.get::<Vec<Expr>>(b + 6)?,
        ),
        ..Default::default()
    }))))
}

/// `FunctionCallKeyword: FunctionNameDatetimePrecision FuncDatetimePrec`
#[inline(always)]
fn r1807<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut args = Vec::new();
    if !p.is_nil(b + 1) {
        args.push(p.get::<Expr>(b + 1)?);
    }
    Ok(Val::Expr(Expr::from(P::new(FuncCallExpr {
        fn_name: p.ci(b)?,
        args: args,
        ..Default::default()
    }))))
}

/// `FunctionCallKeyword: charType '(' ExpressionList ')'`
#[inline(always)]
fn r1808<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut nil_val = {
        let v = Val::None;
        p.value_expr(v)?
    };
    let mut args = p.get::<Vec<Expr>>(b + 2)?;
    Ok(Val::Expr(Expr::from(P::new(FuncCallExpr {
        fn_name: CiStr::from_static("char_func"),
        args: pushed(args, Expr::from(nil_val)),
        ..Default::default()
    }))))
}

/// `FunctionCallKeyword: charType '(' ExpressionList using CharsetName ')'`
#[inline(always)]
fn r1809<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut charset1 = {
        let v = Val::Str(p.ident(b + 4)?);
        value_expr_with(v, "", "")?
    };
    let mut args = p.get::<Vec<Expr>>(b + 2)?;
    Ok(Val::Expr(Expr::from(P::new(FuncCallExpr {
        fn_name: CiStr::from_static("char_func"),
        args: pushed(args, Expr::from(charset1)),
        ..Default::default()
    }))))
}

/// `FunctionCallKeyword: dateType stringLit`
#[inline(always)]
fn r1810<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut expr = {
        let v = Val::Str(p.ident(b + 1)?);
        value_expr_with(v, "", "")?
    };
    Ok(Val::Expr(Expr::from(P::new(FuncCallExpr {
        fn_name: CiStr::from_static("'tidb`.(dateliteral"),
        args: vec![Expr::from(expr)],
        ..Default::default()
    }))))
}

/// `FunctionCallKeyword: timeType stringLit`
#[inline(always)]
fn r1811<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut expr = {
        let v = Val::Str(p.ident(b + 1)?);
        value_expr_with(v, "", "")?
    };
    Ok(Val::Expr(Expr::from(P::new(FuncCallExpr {
        fn_name: CiStr::from_static("'tidb`.(timeliteral"),
        args: vec![Expr::from(expr)],
        ..Default::default()
    }))))
}

/// `FunctionCallKeyword: timestampType stringLit`
#[inline(always)]
fn r1812<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut expr = {
        let v = Val::Str(p.ident(b + 1)?);
        value_expr_with(v, "", "")?
    };
    Ok(Val::Expr(Expr::from(P::new(FuncCallExpr {
        fn_name: CiStr::from_static("'tidb`.(timestampliteral"),
        args: vec![Expr::from(expr)],
        ..Default::default()
    }))))
}

/// `FunctionCallKeyword: insert '(' ExpressionListOpt ')'`
#[inline(always)]
fn r1813<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Expr(Expr::from(P::new(FuncCallExpr {
        fn_name: CiStr::from_static("insert_func"),
        args: p.get::<Vec<Expr>>(b + 2)?,
        ..Default::default()
    }))))
}

/// `FunctionCallKeyword: mod '(' Expression ',' Expression ')'`
#[inline(always)]
fn r1814<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Expr(Expr::from(P::new(BinaryOperationExpr {
        op: Op::Mod,
        l: p.get::<Expr>(b + 2)?,
        r: p.get::<Expr>(b + 4)?,
        pos: 0,
    }))))
}

/// `FunctionCallKeyword: password '(' ExpressionListOpt ')'`
#[inline(always)]
fn r1815<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Expr(Expr::from(P::new(FuncCallExpr {
        fn_name: CiStr::from_static("password"),
        args: p.get::<Vec<Expr>>(b + 2)?,
        ..Default::default()
    }))))
}

/// `FunctionCallNonKeyword: builtinFTSMatchWord '(' ')'`
#[inline(always)]
fn r1816<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Expr(Expr::from(P::new(FuncCallExpr {
        fn_name: CiStr::from_static("fts_match_word"),
        ..Default::default()
    }))))
}

/// `FunctionCallNonKeyword: builtinFTSMatchWord '(' FTSMatchWordArgs ')'`
#[inline(always)]
fn r1817<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Expr(Expr::from(P::new(FuncCallExpr {
        fn_name: CiStr::from_static("fts_match_word"),
        args: p.get::<Vec<Expr>>(b + 2)?,
        ..Default::default()
    }))))
}

/// `FunctionCallNonKeyword: FunctionNameDateArithMultiForms '(' Expression ',' Expression ')'`
#[inline(always)]
fn r1820<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Expr(Expr::from(P::new(FuncCallExpr {
        fn_name: p.ci(b)?,
        args: vec![
            p.get::<Expr>(b + 2)?,
            p.get::<Expr>(b + 4)?,
            Expr::from(P::new(TimeUnitExpr {
                unit: TimeUnitType::Day,
                ..Default::default()
            })),
        ],
        ..Default::default()
    }))))
}

/// `FunctionCallNonKeyword: FunctionNameDateArithMultiForms '(' Expression ',' interval Expression TimeUnit ')'`
#[inline(always)]
fn r1821<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Expr(Expr::from(P::new(FuncCallExpr {
        fn_name: p.ci(b)?,
        args: vec![
            p.get::<Expr>(b + 2)?,
            p.get::<Expr>(b + 5)?,
            Expr::from(P::new(TimeUnitExpr {
                unit: *p.peek::<TimeUnitType>(b + 6)?,
                ..Default::default()
            })),
        ],
        ..Default::default()
    }))))
}

/// `FunctionCallNonKeyword: builtinExtract '(' TimeUnit from Expression ')'`
#[inline(always)]
fn r1823<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut time_unit = P::new(TimeUnitExpr {
        unit: *p.peek::<TimeUnitType>(b + 2)?,
        ..Default::default()
    });
    Ok(Val::Expr(Expr::from(P::new(FuncCallExpr {
        fn_name: p.ci(b)?,
        args: vec![Expr::from(time_unit), p.get::<Expr>(b + 4)?],
        ..Default::default()
    }))))
}

/// `FunctionCallNonKeyword: getFormat '(' GetFormatSelector ',' Expression ')'`
#[inline(always)]
fn r1824<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Expr(Expr::from(P::new(FuncCallExpr {
        fn_name: p.ci(b)?,
        args: vec![
            Expr::from(P::new(GetFormatSelectorExpr {
                selector: *p.peek::<GetFormatSelectorType>(b + 2)?,
                ..Default::default()
            })),
            p.get::<Expr>(b + 4)?,
        ],
        ..Default::default()
    }))))
}

/// `FunctionCallNonKeyword: builtinPosition '(' BitExpr in Expression ')'`
#[inline(always)]
fn r1825<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Expr(Expr::from(P::new(FuncCallExpr {
        fn_name: p.ci(b)?,
        args: vec![p.get::<Expr>(b + 2)?, p.get::<Expr>(b + 4)?],
        ..Default::default()
    }))))
}

/// `FunctionCallNonKeyword: builtinSubstring '(' Expression ',' Expression ',' Expression ')'`
#[inline(always)]
fn r1828<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Expr(Expr::from(P::new(FuncCallExpr {
        fn_name: p.ci(b)?,
        args: vec![
            p.get::<Expr>(b + 2)?,
            p.get::<Expr>(b + 4)?,
            p.get::<Expr>(b + 6)?,
        ],
        ..Default::default()
    }))))
}

/// `FunctionCallNonKeyword: timestampAdd '(' TimestampUnit ',' Expression ',' Expression ')'`
#[inline(always)]
fn r1830<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Expr(Expr::from(P::new(FuncCallExpr {
        fn_name: p.ci(b)?,
        args: vec![
            Expr::from(P::new(TimeUnitExpr {
                unit: *p.peek::<TimeUnitType>(b + 2)?,
                ..Default::default()
            })),
            p.get::<Expr>(b + 4)?,
            p.get::<Expr>(b + 6)?,
        ],
        ..Default::default()
    }))))
}

/// `FunctionCallNonKeyword: builtinTrim '(' Expression ')'`
#[inline(always)]
fn r1832<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Expr(Expr::from(P::new(FuncCallExpr {
        fn_name: p.ci(b)?,
        args: vec![p.get::<Expr>(b + 2)?],
        ..Default::default()
    }))))
}

/// `FunctionCallNonKeyword: builtinTrim '(' Expression from Expression ')'`
#[inline(always)]
fn r1833<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Expr(Expr::from(P::new(FuncCallExpr {
        fn_name: p.ci(b)?,
        args: vec![p.get::<Expr>(b + 4)?, p.get::<Expr>(b + 2)?],
        ..Default::default()
    }))))
}

/// `FunctionCallNonKeyword: builtinTrim '(' TrimDirection from Expression ')'`
#[inline(always)]
fn r1834<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut space_val = {
        let v = Val::Str(Str::from_static(" "));
        p.value_expr(v)?
    };
    let mut direction = P::new(TrimDirectionExpr {
        direction: *p.peek::<TrimDirectionType>(b + 2)?,
        ..Default::default()
    });
    Ok(Val::Expr(Expr::from(P::new(FuncCallExpr {
        fn_name: p.ci(b)?,
        args: vec![
            p.get::<Expr>(b + 4)?,
            Expr::from(space_val),
            Expr::from(direction),
        ],
        ..Default::default()
    }))))
}

/// `FunctionCallNonKeyword: builtinTrim '(' TrimDirection Expression from Expression ')'`
#[inline(always)]
fn r1835<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut direction = P::new(TrimDirectionExpr {
        direction: *p.peek::<TrimDirectionType>(b + 2)?,
        ..Default::default()
    });
    Ok(Val::Expr(Expr::from(P::new(FuncCallExpr {
        fn_name: p.ci(b)?,
        args: vec![
            p.get::<Expr>(b + 5)?,
            p.get::<Expr>(b + 3)?,
            Expr::from(direction),
        ],
        ..Default::default()
    }))))
}

/// `FunctionCallNonKeyword: weightString '(' Expression as Char FieldLen ')'`
#[inline(always)]
fn r1837<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut yy = Val::None;
    yy = Val::Expr(Expr::from(P::new(FuncCallExpr {
        fn_name: p.ci(b)?,
        args: vec![
            p.get::<Expr>(b + 2)?,
            Expr::from({
                let v = Val::Str(Str::from_static("CHAR"));
                p.value_expr(v)?
            }),
            Expr::from({
                let v = p.take(b + 5);
                p.value_expr(v)?
            }),
        ],
        ..Default::default()
    })));
    Ok(yy)
}

/// `FunctionCallNonKeyword: weightString '(' Expression as binaryType FieldLen ')'`
#[inline(always)]
fn r1838<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut yy = Val::None;
    yy = Val::Expr(Expr::from(P::new(FuncCallExpr {
        fn_name: p.ci(b)?,
        args: vec![
            p.get::<Expr>(b + 2)?,
            Expr::from({
                let v = Val::Str(Str::from_static("BINARY"));
                p.value_expr(v)?
            }),
            Expr::from({
                let v = p.take(b + 5);
                p.value_expr(v)?
            }),
        ],
        ..Default::default()
    })));
    Ok(yy)
}

/// `GetFormatSelector: dateType`
#[inline(always)]
fn r1842<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::GetFormatSelectorType(GetFormatSelectorType::Date))
}

/// `GetFormatSelector: datetimeType`
#[inline(always)]
fn r1843<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::GetFormatSelectorType(GetFormatSelectorType::Datetime))
}

/// `GetFormatSelector: timeType`
#[inline(always)]
fn r1844<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::GetFormatSelectorType(GetFormatSelectorType::Time))
}

/// `TrimDirection: both`
#[inline(always)]
fn r1850<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::TrimDirectionType(TrimDirectionType::Both))
}

/// `TrimDirection: leading`
#[inline(always)]
fn r1851<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::TrimDirectionType(TrimDirectionType::Leading))
}

/// `TrimDirection: trailing`
#[inline(always)]
fn r1852<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::TrimDirectionType(TrimDirectionType::Trailing))
}

/// `FunctionNameSequence: lastval '(' TableName ')'`
#[inline(always)]
fn r1853<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut obj_name_expr = P::new(TableNameExpr {
        name: p.get::<P<TableName>>(b + 2)?,
        pos: 0,
    });
    Ok(Val::Expr(Expr::from(P::new(FuncCallExpr {
        fn_name: CiStr::from_static("lastval"),
        args: vec![Expr::from(obj_name_expr)],
        ..Default::default()
    }))))
}

/// `FunctionNameSequence: setval '(' TableName ',' SignedNum ')'`
#[inline(always)]
fn r1854<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut obj_name_expr = P::new(TableNameExpr {
        name: p.get::<P<TableName>>(b + 2)?,
        pos: 0,
    });
    let mut value_expr = {
        let v = p.take(b + 4);
        p.value_expr(v)?
    };
    Ok(Val::Expr(Expr::from(P::new(FuncCallExpr {
        fn_name: CiStr::from_static("setval"),
        args: vec![Expr::from(obj_name_expr), Expr::from(value_expr)],
        ..Default::default()
    }))))
}

/// `SumExpr: avg '(' BuggyDefaultFalseDistinctOpt Expression ')' OptWindowingClause`
#[inline(always)]
fn r1856<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut yy = Val::None;
    if !p.is_nil(b + 5) {
        yy = Val::Expr(Expr::from(P::new(WindowFuncExpr {
            name: p.ident(b)?,
            args: vec![p.get::<Expr>(b + 3)?],
            distinct: *p.peek::<bool>(b + 2)?,
            spec: p.get::<P<WindowSpec>>(b + 5)?.into_inner(),
            ..Default::default()
        })));
    } else {
        yy = Val::Expr(Expr::from(P::new(AggregateFuncExpr {
            f: p.ident(b)?,
            args: vec![p.get::<Expr>(b + 3)?],
            distinct: *p.peek::<bool>(b + 2)?,
            ..Default::default()
        })));
    }
    Ok(yy)
}

/// `SumExpr: builtinApproxCountDistinct '(' ExpressionList ')'`
#[inline(always)]
fn r1857<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Expr(Expr::from(P::new(AggregateFuncExpr {
        f: p.ident(b)?,
        args: p.get::<Vec<Expr>>(b + 2)?,
        distinct: false,
        ..Default::default()
    }))))
}

/// `SumExpr: builtinApproxPercentile '(' ExpressionList ')'`
#[inline(always)]
fn r1858<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Expr(Expr::from(P::new(AggregateFuncExpr {
        f: p.ident(b)?,
        args: p.get::<Vec<Expr>>(b + 2)?,
        ..Default::default()
    }))))
}

/// `SumExpr: builtinBitAnd '(' Expression ')' OptWindowingClause`
#[inline(always)]
fn r1859<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut yy = Val::None;
    if !p.is_nil(b + 4) {
        yy = Val::Expr(Expr::from(P::new(WindowFuncExpr {
            name: p.ident(b)?,
            args: vec![p.get::<Expr>(b + 2)?],
            spec: p.get::<P<WindowSpec>>(b + 4)?.into_inner(),
            ..Default::default()
        })));
    } else {
        yy = Val::Expr(Expr::from(P::new(AggregateFuncExpr {
            f: p.ident(b)?,
            args: vec![p.get::<Expr>(b + 2)?],
            ..Default::default()
        })));
    }
    Ok(yy)
}

/// `SumExpr: builtinBitAnd '(' all Expression ')' OptWindowingClause`
#[inline(always)]
fn r1860<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut yy = Val::None;
    if !p.is_nil(b + 5) {
        yy = Val::Expr(Expr::from(P::new(WindowFuncExpr {
            name: p.ident(b)?,
            args: vec![p.get::<Expr>(b + 3)?],
            spec: p.get::<P<WindowSpec>>(b + 5)?.into_inner(),
            ..Default::default()
        })));
    } else {
        yy = Val::Expr(Expr::from(P::new(AggregateFuncExpr {
            f: p.ident(b)?,
            args: vec![p.get::<Expr>(b + 3)?],
            ..Default::default()
        })));
    }
    Ok(yy)
}

/// `SumExpr: builtinCount '(' DistinctKwd ExpressionList ')'`
#[inline(always)]
fn r1865<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Expr(Expr::from(P::new(AggregateFuncExpr {
        f: p.ident(b)?,
        args: p.get::<Vec<Expr>>(b + 3)?,
        distinct: true,
        ..Default::default()
    }))))
}

/// `SumExpr: builtinCount '(' '*' ')' OptWindowingClause`
#[inline(always)]
fn r1868<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut yy = Val::None;
    let mut args = vec![Expr::from({
        let v = Val::Int(1);
        p.value_expr(v)?
    })];
    if !p.is_nil(b + 4) {
        yy = Val::Expr(Expr::from(P::new(WindowFuncExpr {
            name: p.ident(b)?,
            args: args,
            spec: p.get::<P<WindowSpec>>(b + 4)?.into_inner(),
            ..Default::default()
        })));
    } else {
        yy = Val::Expr(Expr::from(P::new(AggregateFuncExpr {
            f: p.ident(b)?,
            args: args,
            ..Default::default()
        })));
    }
    Ok(yy)
}

/// `SumExpr: builtinGroupConcat '(' BuggyDefaultFalseDistinctOpt ExpressionList OrderByOptional OptGConcatSeparator ')' OptWindowingClause`
#[inline(always)]
fn r1869<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut yy = Val::None;
    let mut args = p.get::<Vec<Expr>>(b + 3)?;
    args.push(p.get::<Expr>(b + 5)?);
    if !p.is_nil(b + 7) {
        yy = Val::Expr(Expr::from(P::new(WindowFuncExpr {
            name: p.ident(b)?,
            args: args,
            distinct: *p.peek::<bool>(b + 2)?,
            spec: p.get::<P<WindowSpec>>(b + 7)?.into_inner(),
            ..Default::default()
        })));
    } else {
        let mut agg = P::new(AggregateFuncExpr {
            f: p.ident(b)?,
            args: args,
            distinct: *p.peek::<bool>(b + 2)?,
            ..Default::default()
        });
        if !p.is_nil(b + 4) {
            agg.order = Some(p.get::<P<OrderByClause>>(b + 4)?);
        }
        yy = Val::Expr(Expr::from(agg));
    }
    Ok(yy)
}

/// `SumExpr: builtinStddevPop '(' BuggyDefaultFalseDistinctOpt Expression ')' OptWindowingClause`
#[inline(always)]
fn r1878<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut yy = Val::None;
    if !p.is_nil(b + 5) {
        yy = Val::Expr(Expr::from(P::new(WindowFuncExpr {
            name: Str::from_static("stddev_pop"),
            args: vec![p.get::<Expr>(b + 3)?],
            distinct: *p.peek::<bool>(b + 2)?,
            spec: p.get::<P<WindowSpec>>(b + 5)?.into_inner(),
            ..Default::default()
        })));
    } else {
        yy = Val::Expr(Expr::from(P::new(AggregateFuncExpr {
            f: Str::from_static("stddev_pop"),
            args: vec![p.get::<Expr>(b + 3)?],
            distinct: *p.peek::<bool>(b + 2)?,
            ..Default::default()
        })));
    }
    Ok(yy)
}

/// `SumExpr: builtinVarPop '(' BuggyDefaultFalseDistinctOpt Expression ')' OptWindowingClause`
#[inline(always)]
fn r1880<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut yy = Val::None;
    if !p.is_nil(b + 5) {
        yy = Val::Expr(Expr::from(P::new(WindowFuncExpr {
            name: Str::from_static("var_pop"),
            args: vec![p.get::<Expr>(b + 3)?],
            distinct: *p.peek::<bool>(b + 2)?,
            spec: p.get::<P<WindowSpec>>(b + 5)?.into_inner(),
            ..Default::default()
        })));
    } else {
        yy = Val::Expr(Expr::from(P::new(AggregateFuncExpr {
            f: Str::from_static("var_pop"),
            args: vec![p.get::<Expr>(b + 3)?],
            distinct: *p.peek::<bool>(b + 2)?,
            ..Default::default()
        })));
    }
    Ok(yy)
}

/// `SumExpr: jsonObjectAgg '(' Expression ',' Expression ')' OptWindowingClause`
#[inline(always)]
fn r1884<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut yy = Val::None;
    if !p.is_nil(b + 6) {
        yy = Val::Expr(Expr::from(P::new(WindowFuncExpr {
            name: p.ident(b)?,
            args: vec![p.get::<Expr>(b + 2)?, p.get::<Expr>(b + 4)?],
            spec: p.get::<P<WindowSpec>>(b + 6)?.into_inner(),
            ..Default::default()
        })));
    } else {
        yy = Val::Expr(Expr::from(P::new(AggregateFuncExpr {
            f: p.ident(b)?,
            args: vec![p.get::<Expr>(b + 2)?, p.get::<Expr>(b + 4)?],
            ..Default::default()
        })));
    }
    Ok(yy)
}

/// `SumExpr: jsonObjectAgg '(' all Expression ',' Expression ')' OptWindowingClause`
#[inline(always)]
fn r1885<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut yy = Val::None;
    if !p.is_nil(b + 7) {
        yy = Val::Expr(Expr::from(P::new(WindowFuncExpr {
            name: p.ident(b)?,
            args: vec![p.get::<Expr>(b + 3)?, p.get::<Expr>(b + 5)?],
            spec: p.get::<P<WindowSpec>>(b + 7)?.into_inner(),
            ..Default::default()
        })));
    } else {
        yy = Val::Expr(Expr::from(P::new(AggregateFuncExpr {
            f: p.ident(b)?,
            args: vec![p.get::<Expr>(b + 3)?, p.get::<Expr>(b + 5)?],
            ..Default::default()
        })));
    }
    Ok(yy)
}

/// `SumExpr: jsonObjectAgg '(' Expression ',' all Expression ')' OptWindowingClause`
#[inline(always)]
fn r1886<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut yy = Val::None;
    if !p.is_nil(b + 7) {
        yy = Val::Expr(Expr::from(P::new(WindowFuncExpr {
            name: p.ident(b)?,
            args: vec![p.get::<Expr>(b + 2)?, p.get::<Expr>(b + 5)?],
            spec: p.get::<P<WindowSpec>>(b + 7)?.into_inner(),
            ..Default::default()
        })));
    } else {
        yy = Val::Expr(Expr::from(P::new(AggregateFuncExpr {
            f: p.ident(b)?,
            args: vec![p.get::<Expr>(b + 2)?, p.get::<Expr>(b + 5)?],
            ..Default::default()
        })));
    }
    Ok(yy)
}

/// `SumExpr: jsonObjectAgg '(' all Expression ',' all Expression ')' OptWindowingClause`
#[inline(always)]
fn r1887<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut yy = Val::None;
    if !p.is_nil(b + 8) {
        yy = Val::Expr(Expr::from(P::new(WindowFuncExpr {
            name: p.ident(b)?,
            args: vec![p.get::<Expr>(b + 3)?, p.get::<Expr>(b + 6)?],
            spec: p.get::<P<WindowSpec>>(b + 8)?.into_inner(),
            ..Default::default()
        })));
    } else {
        yy = Val::Expr(Expr::from(P::new(AggregateFuncExpr {
            f: p.ident(b)?,
            args: vec![p.get::<Expr>(b + 3)?, p.get::<Expr>(b + 6)?],
            ..Default::default()
        })));
    }
    Ok(yy)
}

/// `OptGConcatSeparator: `
#[inline(always)]
fn r1888<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut yy = Val::None;
    yy = Val::ValueExpr({
        let v = Val::Str(Str::from_static(","));
        p.value_expr(v)?
    });
    Ok(yy)
}

/// `OptGConcatSeparator: separator stringLit`
#[inline(always)]
fn r1889<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut yy = Val::None;
    yy = Val::ValueExpr({
        let v = Val::Str(p.ident(b + 1)?);
        p.value_expr(v)?
    });
    Ok(yy)
}

/// `FTSQueryField: ColumnName with parser Identifier`
#[inline(always)]
fn r1893<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut parser_type = full_text_parser_type(p.ident_ref(b + 3)?);
    if parser_type == FullTextParserType::Invalid {
        let e = p.errorf(
            "unknown full-text parser %s",
            &[Arg::S(bytes(p.ident_ref(b + 3)?))],
        );
        p.append_error(e);
        return Err(Abort);
    }
    Ok(Val::Expr(Expr::from(P::new(FTSQueryFieldExpr {
        expr: Expr::from(P::new(ColumnNameExpr {
            name: p.get::<P<ColumnName>>(b)?,
            pos: 0,
        })),
        parser_name: Str::from_static(parser_type.sql_name()),
        pos: 0,
    }))))
}

/// `FunctionCallGeneric: Identifier '.' Identifier '(' ExpressionListOpt ')'`
#[inline(always)]
fn r1895<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut tp: FuncCallExprType = Default::default();
    if is_in_token_map(p.ident_ref(b + 2)?) {
        tp = FuncCallExprType::Keyword;
    } else {
        tp = FuncCallExprType::Generic;
    }
    Ok(Val::Expr(Expr::from(P::new(FuncCallExpr {
        tp: tp,
        schema: p.ci(b)?,
        fn_name: p.ci(b + 2)?,
        args: p.get::<Vec<Expr>>(b + 4)?,
        ..Default::default()
    }))))
}

/// `FuncDatetimePrec: '(' intLit ')'`
#[inline(always)]
fn r1898<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut expr = {
        let v = p.take(b + 1);
        p.value_expr(v)?
    };
    Ok(Val::ValueExpr(expr))
}

/// `TimeUnit: secondMicrosecond`
#[inline(always)]
fn r1900<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::TimeUnitType(TimeUnitType::SecondMicrosecond))
}

/// `TimeUnit: minuteMicrosecond`
#[inline(always)]
fn r1901<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::TimeUnitType(TimeUnitType::MinuteMicrosecond))
}

/// `TimeUnit: minuteSecond`
#[inline(always)]
fn r1902<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::TimeUnitType(TimeUnitType::MinuteSecond))
}

/// `TimeUnit: hourMicrosecond`
#[inline(always)]
fn r1903<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::TimeUnitType(TimeUnitType::HourMicrosecond))
}

/// `TimeUnit: hourSecond`
#[inline(always)]
fn r1904<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::TimeUnitType(TimeUnitType::HourSecond))
}

/// `TimeUnit: hourMinute`
#[inline(always)]
fn r1905<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::TimeUnitType(TimeUnitType::HourMinute))
}

/// `TimeUnit: dayMicrosecond`
#[inline(always)]
fn r1906<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::TimeUnitType(TimeUnitType::DayMicrosecond))
}

/// `TimeUnit: daySecond`
#[inline(always)]
fn r1907<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::TimeUnitType(TimeUnitType::DaySecond))
}

/// `TimeUnit: dayMinute`
#[inline(always)]
fn r1908<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::TimeUnitType(TimeUnitType::DayMinute))
}

/// `TimeUnit: dayHour`
#[inline(always)]
fn r1909<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::TimeUnitType(TimeUnitType::DayHour))
}

/// `TimeUnit: yearMonth`
#[inline(always)]
fn r1910<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::TimeUnitType(TimeUnitType::YearMonth))
}

/// `TimestampUnit: microsecond`
#[inline(always)]
fn r1911<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::TimeUnitType(TimeUnitType::Microsecond))
}

/// `TimestampUnit: second`
#[inline(always)]
fn r1912<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::TimeUnitType(TimeUnitType::Second))
}

/// `TimestampUnit: minute`
#[inline(always)]
fn r1913<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::TimeUnitType(TimeUnitType::Minute))
}

/// `TimestampUnit: hour`
#[inline(always)]
fn r1914<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::TimeUnitType(TimeUnitType::Hour))
}

/// `TimestampUnit: day`
#[inline(always)]
fn r1915<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::TimeUnitType(TimeUnitType::Day))
}

/// `TimestampUnit: week`
#[inline(always)]
fn r1916<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::TimeUnitType(TimeUnitType::Week))
}

/// `TimestampUnit: month`
#[inline(always)]
fn r1917<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::TimeUnitType(TimeUnitType::Month))
}

/// `TimestampUnit: quarter`
#[inline(always)]
fn r1918<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::TimeUnitType(TimeUnitType::Quarter))
}

/// `TimestampUnit: yearType`
#[inline(always)]
fn r1919<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::TimeUnitType(TimeUnitType::Year))
}

/// `WhenClauseList: WhenClause`
#[inline(always)]
fn r1930<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::WhenClauseList(vec![
        p.get::<P<WhenClause>>(b)?.into_inner(),
    ]))
}

/// `WhenClauseList: WhenClauseList WhenClause`
#[inline(always)]
fn r1931<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::WhenClauseList(pushed(
        p.get::<Vec<WhenClause>>(b)?,
        p.get::<P<WhenClause>>(b + 1)?.into_inner(),
    )))
}

/// `WhenClause: when Expression then Expression`
#[inline(always)]
fn r1932<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::WhenClause(P::new(WhenClause {
        expr: p.get::<Expr>(b + 1)?,
        result: p.get::<Expr>(b + 3)?,
    })))
}

/// `ElseOpt: elseKwd Expression`
#[inline(always)]
fn r1934<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Expr(p.get::<Expr>(b + 1)?))
}

/// `CastType: binaryType OptFieldLen`
#[inline(always)]
fn r1935<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut tp = P::new(FieldType::new(mysql::TYPE_VAR_STRING));
    tp.set_flen(*p.peek::<i64>(b + 1)?);
    if tp.get_flen() != -1 {
        tp.set_type(mysql::TYPE_STRING);
    }
    tp.set_charset("binary");
    tp.set_collate("binary");
    tp.add_flag(mysql::BINARY_FLAG);
    Ok(Val::FieldType(tp))
}

/// `CastType: Char OptFieldLen OptBinary`
#[inline(always)]
fn r1936<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut tp = P::new(FieldType::new(mysql::TYPE_VAR_STRING));
    tp.set_flen(*p.peek::<i64>(b + 1)?);
    tp.set_charset(&p.peek::<P<OptBinary>>(b + 2)?.charset);
    if p.peek::<P<OptBinary>>(b + 2)?.is_binary {
        tp.add_flag(mysql::BINARY_FLAG);
        tp.set_charset("binary");
        tp.set_collate("binary");
    } else if !tp.get_charset().is_empty() {
        let mut co = match charset::default_collation(&tp.get_charset()) {
            Ok(v) => v,
            Err(err) => {
                let e = p.errorf(
                    "Get collation error for charset: %s",
                    &[Arg::S(bytes(&tp.get_charset()))],
                );
                p.append_error(e);
                return Err(Abort);
            }
        };
        tp.set_collate(&co);
        p.explicit_charset = true;
    } else {
        tp.set_charset(&p.options.charset);
        tp.set_collate(&p.options.collation);
    }
    Ok(Val::FieldType(tp))
}

/// `CastType: dateType`
#[inline(always)]
fn r1937<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut tp = P::new(FieldType::new(mysql::TYPE_DATE));
    tp.set_charset("binary");
    tp.set_collate("binary");
    tp.add_flag(mysql::BINARY_FLAG);
    Ok(Val::FieldType(tp))
}

/// `CastType: yearType`
#[inline(always)]
fn r1938<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut tp = P::new(FieldType::new(mysql::TYPE_YEAR));
    tp.set_charset("binary");
    tp.set_collate("binary");
    tp.add_flag(mysql::BINARY_FLAG);
    Ok(Val::FieldType(tp))
}

/// `CastType: datetimeType OptFieldLen`
#[inline(always)]
fn r1939<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut tp = P::new(FieldType::new(mysql::TYPE_DATETIME));
    let (mut flen, _) = default_length_for_cast(mysql::TYPE_DATETIME);
    tp.set_flen(flen);
    tp.set_decimal(*p.peek::<i64>(b + 1)?);
    if tp.get_decimal() > 0 {
        let n = ((tp.get_flen() + 1) + tp.get_decimal());
        tp.set_flen(n);
    }
    tp.set_charset("binary");
    tp.set_collate("binary");
    tp.add_flag(mysql::BINARY_FLAG);
    Ok(Val::FieldType(tp))
}

/// `CastType: decimalType FloatOpt`
#[inline(always)]
fn r1940<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut fopt = p.get::<P<FloatOpt>>(b + 1)?;
    let mut tp = P::new(FieldType::new(mysql::TYPE_NEW_DECIMAL));
    tp.set_flen(fopt.flen);
    tp.set_decimal(fopt.decimal);
    tp.set_charset("binary");
    tp.set_collate("binary");
    tp.add_flag(mysql::BINARY_FLAG);
    Ok(Val::FieldType(tp))
}

/// `CastType: timeType OptFieldLen`
#[inline(always)]
fn r1941<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut tp = P::new(FieldType::new(mysql::TYPE_DURATION));
    let (mut flen, _) = default_length_for_cast(mysql::TYPE_DURATION);
    tp.set_flen(flen);
    tp.set_decimal(*p.peek::<i64>(b + 1)?);
    if tp.get_decimal() > 0 {
        let n = ((tp.get_flen() + 1) + tp.get_decimal());
        tp.set_flen(n);
    }
    tp.set_charset("binary");
    tp.set_collate("binary");
    tp.add_flag(mysql::BINARY_FLAG);
    Ok(Val::FieldType(tp))
}

/// `CastType: signed OptInteger`
#[inline(always)]
fn r1942<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut tp = P::new(FieldType::new(mysql::TYPE_LONGLONG));
    tp.set_charset("binary");
    tp.set_collate("binary");
    tp.add_flag(mysql::BINARY_FLAG);
    Ok(Val::FieldType(tp))
}

/// `CastType: unsigned OptInteger`
#[inline(always)]
fn r1943<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut tp = P::new(FieldType::new(mysql::TYPE_LONGLONG));
    tp.add_flag(160);
    tp.set_charset("binary");
    tp.set_collate("binary");
    Ok(Val::FieldType(tp))
}

/// `CastType: jsonType`
#[inline(always)]
fn r1944<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut tp = P::new(FieldType::new(mysql::TYPE_JSON));
    tp.add_flag(262272);
    tp.set_charset("utf8mb4");
    tp.set_collate("utf8mb4_bin");
    Ok(Val::FieldType(tp))
}

/// `CastType: doubleType PrecisionOpt`
#[inline(always)]
fn r1945<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut tp = P::new(FieldType::new(mysql::TYPE_DOUBLE));
    let (mut flen, mut decimal) = default_length_for_cast(mysql::TYPE_DOUBLE);
    tp.set_flen(flen);
    tp.set_decimal(decimal);
    tp.add_flag(mysql::BINARY_FLAG);
    tp.set_charset("binary");
    tp.set_collate("binary");
    Ok(Val::FieldType(tp))
}

/// `CastType: floatType FloatOpt`
#[inline(always)]
fn r1946<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut tp = P::new(FieldType::new(mysql::TYPE_FLOAT));
    let mut fopt = p.get::<P<FloatOpt>>(b + 1)?;
    if fopt.flen >= 54 {
        let e = errs::ERR_TOO_BIG_PRECISION.with(&[
            Arg::I((fopt.flen) as i64),
            Arg::S(bytes("CAST")),
            Arg::I((53) as i64),
        ]);
        p.append_error(e);
    } else if fopt.flen >= 25 {
        tp = P::new(FieldType::new(mysql::TYPE_DOUBLE));
    }
    let (mut flen, mut decimal) = default_length_for_cast(tp.get_type());
    tp.set_flen(flen);
    tp.set_decimal(decimal);
    tp.add_flag(mysql::BINARY_FLAG);
    tp.set_charset("binary");
    tp.set_collate("binary");
    Ok(Val::FieldType(tp))
}

/// `CastType: realType`
#[inline(always)]
fn r1947<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut tp: Option<P<FieldType>> = Default::default();
    if p.sql_mode().has_real_as_float_mode() {
        tp = Some(P::new(FieldType::new(mysql::TYPE_FLOAT)));
    } else {
        tp = Some(P::new(FieldType::new(mysql::TYPE_DOUBLE)));
    }
    let (mut flen, mut decimal) = default_length_for_cast(nn!(tp.as_ref()).get_type());
    nn!(tp.as_mut()).set_flen(flen);
    nn!(tp.as_mut()).set_decimal(decimal);
    nn!(tp.as_mut()).add_flag(mysql::BINARY_FLAG);
    nn!(tp.as_mut()).set_charset("binary");
    nn!(tp.as_mut()).set_collate("binary");
    Ok(tp.map_or(Val::None, Val::FieldType))
}

/// `CastType: vectorType OptVectorElementType OptFieldLen`
#[inline(always)]
fn r1948<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut element_type = p.get::<P<VectorElementType>>(b + 1)?;
    if element_type.tp != mysql::TYPE_FLOAT {
        let e = p.errorf("Only VECTOR is supported for now", &[]);
        p.append_error(e);
    }
    let mut tp = P::new(FieldType::new(mysql::TYPE_TIDB_VECTOR_FLOAT32));
    tp.set_flen(*p.peek::<i64>(b + 2)?);
    tp.set_decimal(0);
    tp.set_charset("binary");
    tp.set_collate("binary");
    Ok(Val::FieldType(tp))
}

/// `CastType: GeometrySubtypeName`
#[inline(always)]
fn r1949<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut tp = P::new(FieldType::new(mysql::TYPE_GEOMETRY));
    tp.set_geometry_type(*p.peek::<GeometryType>(b)?);
    tp.add_flag(mysql::BINARY_FLAG);
    tp.set_charset("binary");
    tp.set_collate("binary");
    Ok(Val::FieldType(tp))
}

/// `Priority: lowPriority`
#[inline(always)]
fn r1950<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::PriorityEnum(PriorityEnum::LowPriority))
}

/// `Priority: highPriority`
#[inline(always)]
fn r1951<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::PriorityEnum(PriorityEnum::HighPriority))
}

/// `Priority: delayed`
#[inline(always)]
fn r1952<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::PriorityEnum(PriorityEnum::DelayedPriority))
}

/// `PriorityOpt: `
#[inline(always)]
fn r1953<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::PriorityEnum(PriorityEnum::NoPriority))
}

/// `TableName: Identifier`
#[inline(always)]
fn r1955<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::TableName(P::new(TableName {
        name: p.ci(b)?,
        ..Default::default()
    })))
}

/// `TableName: Identifier '.' Identifier`
#[inline(always)]
fn r1956<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut schema = p.ident(b)?;
    if is_incorrect_identifier_name(&schema) {
        let e = errs::ERR_WRONG_DB_NAME.with(&[Arg::S(bytes(&schema))]);
        p.append_error(e);
        return Err(Abort);
    }
    Ok(Val::TableName(P::new(TableName {
        schema: CiStr::new(schema),
        name: p.ci(b + 2)?,
        ..Default::default()
    })))
}

/// `TableName: '*' '.' Identifier`
#[inline(always)]
fn r1957<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::TableName(P::new(TableName {
        schema: CiStr::from_static("*"),
        name: p.ci(b + 2)?,
        ..Default::default()
    })))
}

/// `TableNameList: TableName`
#[inline(always)]
fn r1958<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut tbl = vec![p.get::<P<TableName>>(b)?.into_inner()];
    Ok(Val::TableNameList(tbl))
}

/// `TableNameList: TableNameList ',' TableName`
#[inline(always)]
fn r1959<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::TableNameList(pushed(
        p.get::<Vec<TableName>>(b)?,
        p.get::<P<TableName>>(b + 2)?.into_inner(),
    )))
}

/// `TableNameOptWild: Identifier '.' Identifier OptWild`
#[inline(always)]
fn r1961<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::TableName(P::new(TableName {
        schema: p.ci(b)?,
        name: p.ci(b + 2)?,
        ..Default::default()
    })))
}

/// `PreparedStmt: prepare Identifier from PrepareSQL`
#[inline(always)]
fn r1968<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut sql_text: Str = Default::default();
    let mut sql_var: Option<P<VariableExpr>> = Default::default();
    match p.take(b + 3) {
        Val::Str(mut x) => {
            sql_text = x;
        }
        Val::VariableExpr(mut x) => {
            sql_var = Some(x);
        }
        Val::Expr(Expr::Variable(mut x)) => {
            sql_var = Some(x);
        }
        _ => {}
    }
    Ok(Val::Stmt(Stmt::from(P::new(PrepareStmt {
        name: p.ident(b + 1)?,
        sql_text: sql_text,
        sql_var: sql_var,
        ..Default::default()
    }))))
}

/// `PrepareSQL: stringLit`
#[inline(always)]
fn r1969<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Str(p.ident(b)?))
}

/// `PrepareSQL: UserVariable`
#[inline(always)]
fn r1970<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Expr(p.get::<Expr>(b)?))
}

/// `ExecuteStmt: execute Identifier`
#[inline(always)]
fn r1971<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(ExecuteStmt {
        name: p.ident(b + 1)?,
        ..Default::default()
    }))))
}

/// `ExecuteStmt: execute Identifier using UserVariableList`
#[inline(always)]
fn r1972<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(ExecuteStmt {
        name: p.ident(b + 1)?,
        using_vars: p.get::<Vec<Expr>>(b + 3)?,
        ..Default::default()
    }))))
}

/// `DeallocateStmt: DeallocateSym prepare Identifier`
#[inline(always)]
fn r1975<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(DeallocateStmt {
        name: p.ident(b + 2)?,
        ..Default::default()
    }))))
}

/// `RollbackStmt: rollback WorkOpt`
#[inline(always)]
fn r1978<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(RollbackStmt::default()))))
}

/// `RollbackStmt: rollback WorkOpt CompletionTypeWithinTransaction`
#[inline(always)]
fn r1979<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(RollbackStmt {
        completion_type: *p.peek::<CompletionType>(b + 2)?,
        ..Default::default()
    }))))
}

/// `RollbackStmt: rollback WorkOpt to Identifier`
#[inline(always)]
fn r1980<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(RollbackStmt {
        savepoint_name: p.ident(b + 3)?,
        ..Default::default()
    }))))
}

/// `RollbackStmt: rollback WorkOpt to savepoint Identifier`
#[inline(always)]
fn r1981<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(RollbackStmt {
        savepoint_name: p.ident(b + 4)?,
        ..Default::default()
    }))))
}

/// `CompletionTypeWithinTransaction: and chain no release`
#[inline(always)]
fn r1982<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::CompletionType(CompletionType::Chain))
}

/// `CompletionTypeWithinTransaction: and no chain release`
#[inline(always)]
fn r1983<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::CompletionType(CompletionType::Release))
}

/// `CompletionTypeWithinTransaction: and no chain no release`
#[inline(always)]
fn r1984<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::CompletionType(CompletionType::Default))
}

/// `ShutdownStmt: shutdown`
#[inline(always)]
fn r1989<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(ShutdownStmt::default()))))
}

/// `RestartStmt: restart`
#[inline(always)]
fn r1990<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(RestartStmt::default()))))
}

/// `HelpStmt: help stringLit`
#[inline(always)]
fn r1991<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(HelpStmt {
        topic: p.ident(b + 1)?,
        ..Default::default()
    }))))
}

/// `SelectStmtBasic: selectKwd SelectStmtOpts SelectStmtFieldList HavingClause SelectInto`
#[inline(always)]
fn r1992<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut st = P::new(SelectStmt {
        select_stmt_opts: Some(p.peek::<P<SelectStmtOpts>>(b + 1)?.clone()),
        distinct: p.peek::<P<SelectStmtOpts>>(b + 1)?.distinct,
        fields: p.get::<P<FieldList>>(b + 2)?,
        kind: SelectStmtKind::Select,
        select_into_opt: Some(p.get::<P<SelectIntoOption>>(b + 4)?),
        from: Default::default(),
        where_: Default::default(),
        group_by: Default::default(),
        having: Default::default(),
        window_specs: Default::default(),
        order_by: Default::default(),
        limit: Default::default(),
        lock_info: Default::default(),
        table_hints: Default::default(),
        is_in_braces: Default::default(),
        with_before_braces: Default::default(),
        query_block_offset: Default::default(),
        after_set_operator: Default::default(),
        lists: Default::default(),
        with: Default::default(),
        as_view_schema: Default::default(),
        text: Text::default(),
    });
    if !nn!(st.select_stmt_opts.as_ref()).table_hints.is_empty() {
        st.table_hints = nn!(st.select_stmt_opts.as_ref()).table_hints.clone();
    }
    if !p.is_nil(b + 3) {
        st.having = Some(p.get::<P<HavingClause>>(b + 3)?);
    }
    Ok(Val::SelectStmt(st))
}

/// `SelectStmtBasic: selectKwd SelectStmtOpts SelectStmtFieldList HavingClause`
#[inline(always)]
fn r1993<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let opts = p.get::<P<SelectStmtOpts>>(b + 1)?;
    let mut s = P::new(select_stmt(p.get(b + 2)?, SelectStmtKind::Select));
    s.distinct = opts.distinct;
    s.table_hints.clone_from(&opts.table_hints);
    s.select_stmt_opts = Some(opts);
    s.having = p.get_opt(b + 3)?;
    Ok(Val::SelectStmt(s))
}

/// `SelectStmtFromDualTable: SelectStmtBasic FromDual WhereClauseOptional`
#[inline(always)]
fn r1994<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut s = p.get::<P<SelectStmt>>(b)?;
    let end = p.start_offset(b + 1) - 1;
    last_field_text(p, &mut s, end)?;
    if let Some(w) = p.get_opt(b + 2)? {
        s.where_ = Some(w);
    }
    Ok(Val::SelectStmt(s))
}

/// `SelectStmtFromTable: SelectStmtBasic from TableRefsClause WhereClauseOptional SelectStmtGroup HavingClause WindowClauseOptional`
#[inline(always)]
fn r1995<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut s = p.get::<P<SelectStmt>>(b)?;
    s.from = Some(p.get(b + 2)?);
    let end = p.end_offset(b + 1);
    last_field_text(p, &mut s, end)?;
    s.where_ = p.get_opt(b + 3)?;
    s.group_by = p.get_opt(b + 4)?;
    if let Some(h) = p.get_opt(b + 5)? {
        s.having = Some(h);
    }
    s.window_specs = p.get_opt(b + 6)?.unwrap_or_default();
    Ok(Val::SelectStmt(s))
}

/// `TableSampleOpt: tableSample TableSampleMethodOpt '(' Expression TableSampleUnitOpt ')' RepeatableOpt`
#[inline(always)]
fn r1997<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    // TiDB makes a literal without a value of expressions that are not literals.
    Ok(Val::TableSample(P::new(TableSample {
        sample_method: *p.peek(b + 1)?,
        expr: Some(p.get(b + 3)?),
        sample_clause_unit: *p.peek(b + 4)?,
        repeatable_seed: p.get_opt(b + 6)?,
    })))
}

/// `TableSampleOpt: tableSample TableSampleMethodOpt '(' ')' RepeatableOpt`
#[inline(always)]
fn r1998<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut rep_seed: Option<Expr> = Default::default();
    if !p.is_nil(b + 4) {
        rep_seed = Some(Expr::from({
            let v = p.get_opt::<Expr>(b + 4)?.map_or(Val::None, Val::Expr);
            p.value_expr(v)?
        }));
    }
    Ok(Val::TableSample(P::new(TableSample {
        sample_method: *p.peek::<SampleMethodType>(b + 1)?,
        repeatable_seed: rep_seed,
        ..Default::default()
    })))
}

/// `TableSampleMethodOpt: `
#[inline(always)]
fn r1999<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::SampleMethodType(SampleMethodType::None))
}

/// `TableSampleMethodOpt: system`
#[inline(always)]
fn r2000<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::SampleMethodType(SampleMethodType::System))
}

/// `TableSampleMethodOpt: bernoulli`
#[inline(always)]
fn r2001<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::SampleMethodType(SampleMethodType::Bernoulli))
}

/// `TableSampleMethodOpt: regions`
#[inline(always)]
fn r2002<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::SampleMethodType(SampleMethodType::TiDBRegion))
}

/// `TableSampleUnitOpt: `
#[inline(always)]
fn r2003<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::SampleClauseUnitType(SampleClauseUnitType::Default))
}

/// `TableSampleUnitOpt: rows`
#[inline(always)]
fn r2004<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::SampleClauseUnitType(SampleClauseUnitType::Row))
}

/// `TableSampleUnitOpt: percent`
#[inline(always)]
fn r2005<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::SampleClauseUnitType(SampleClauseUnitType::Percent))
}

/// `SelectStmt: SelectStmtBasic WhereClauseOptional SelectStmtGroup OrderByOptional SelectStmtLimitOpt SelectLockOpt SelectStmtIntoOption`
#[inline(always)]
fn r2008<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut st = p.get::<P<SelectStmt>>(b)?;
    if !p.is_nil(b + 5) {
        st.lock_info = Some(p.get::<P<SelectLockInfo>>(b + 5)?);
    }
    if !p.is_nil(b + 1) {
        st.where_ = Some(p.get::<Expr>(b + 1)?);
    }
    if !p.is_nil(b + 2) {
        st.group_by = Some(p.get::<P<GroupByClause>>(b + 2)?);
    }
    if !p.is_nil(b + 3) {
        st.order_by = Some(p.get::<P<OrderByClause>>(b + 3)?);
    }
    if !p.is_nil(b + 4) {
        st.limit = Some(p.get::<P<Limit>>(b + 4)?);
    }
    if !p.is_nil(b + 6) {
        let mut x = p.get::<P<SelectIntoOption>>(b + 6)?;
        x.twice = st.select_into_opt.is_some();
        st.select_into_opt = Some(x);
    }
    Ok(Val::Stmt(Stmt::from(st)))
}

/// `SelectStmt: SelectStmtFromDualTable SelectStmtGroup OrderByOptional SelectStmtLimitOpt SelectLockOpt SelectStmtIntoOption`
#[inline(always)]
fn r2009<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut st = p.get::<P<SelectStmt>>(b)?;
    if !p.is_nil(b + 1) {
        st.group_by = Some(p.get::<P<GroupByClause>>(b + 1)?);
    }
    if !p.is_nil(b + 2) {
        st.order_by = Some(p.get::<P<OrderByClause>>(b + 2)?);
    }
    if !p.is_nil(b + 3) {
        st.limit = Some(p.get::<P<Limit>>(b + 3)?);
    }
    if !p.is_nil(b + 4) {
        st.lock_info = Some(p.get::<P<SelectLockInfo>>(b + 4)?);
    }
    if !p.is_nil(b + 5) {
        let mut x = p.get::<P<SelectIntoOption>>(b + 5)?;
        x.twice = st.select_into_opt.is_some();
        st.select_into_opt = Some(x);
    }
    Ok(Val::Stmt(Stmt::from(st)))
}

/// `SelectStmt: SelectStmtFromTable OrderByOptional SelectStmtLimitOpt SelectLockOpt SelectStmtIntoOption`
#[inline(always)]
fn r2010<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut st = p.get::<P<SelectStmt>>(b)?;
    if !p.is_nil(b + 3) {
        st.lock_info = Some(p.get::<P<SelectLockInfo>>(b + 3)?);
    }
    if !p.is_nil(b + 1) {
        st.order_by = Some(p.get::<P<OrderByClause>>(b + 1)?);
    }
    if !p.is_nil(b + 2) {
        st.limit = Some(p.get::<P<Limit>>(b + 2)?);
    }
    if !p.is_nil(b + 4) {
        let mut x = p.get::<P<SelectIntoOption>>(b + 4)?;
        x.twice = st.select_into_opt.is_some();
        st.select_into_opt = Some(x);
    }
    Ok(Val::Stmt(Stmt::from(st)))
}

/// `SelectStmt: tableKwd TableName OrderByOptional SelectStmtLimitOpt SelectLockOpt SelectStmtIntoOption`
#[inline(always)]
fn r2011<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut st = P::new(SelectStmt {
        kind: SelectStmtKind::Table,
        fields: P::new(FieldList {
            fields: vec![SelectField {
                wild_card: Some(P::new(WildCardField::default())),
                ..Default::default()
            }],
        }),
        select_stmt_opts: Default::default(),
        distinct: Default::default(),
        from: Default::default(),
        where_: Default::default(),
        group_by: Default::default(),
        having: Default::default(),
        window_specs: Default::default(),
        order_by: Default::default(),
        limit: Default::default(),
        lock_info: Default::default(),
        table_hints: Default::default(),
        is_in_braces: Default::default(),
        with_before_braces: Default::default(),
        query_block_offset: Default::default(),
        select_into_opt: Default::default(),
        after_set_operator: Default::default(),
        lists: Default::default(),
        with: Default::default(),
        as_view_schema: Default::default(),
        text: Text::default(),
    });
    let mut ts = P::new(TableSource {
        source: ResultSet::from(p.get::<P<TableName>>(b + 1)?),
        as_name: Default::default(),
        lateral: Default::default(),
        column_names: Default::default(),
    });
    st.from = Some(P::new(TableRefsClause {
        table_refs: Some(P::new(Join {
            left: Some(ResultSet::from(ts)),
            ..Default::default()
        })),
    }));
    if !p.is_nil(b + 2) {
        st.order_by = Some(p.get::<P<OrderByClause>>(b + 2)?);
    }
    if !p.is_nil(b + 3) {
        st.limit = Some(p.get::<P<Limit>>(b + 3)?);
    }
    if !p.is_nil(b + 4) {
        st.lock_info = Some(p.get::<P<SelectLockInfo>>(b + 4)?);
    }
    if !p.is_nil(b + 5) {
        st.select_into_opt = Some(p.get::<P<SelectIntoOption>>(b + 5)?);
    }
    Ok(Val::Stmt(Stmt::from(st)))
}

/// `SelectStmt: values ValuesStmtList OrderByOptional SelectStmtLimitOpt SelectLockOpt SelectStmtIntoOption`
#[inline(always)]
fn r2012<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut st = P::new(SelectStmt {
        kind: SelectStmtKind::Values,
        fields: P::new(FieldList {
            fields: vec![SelectField {
                wild_card: Some(P::new(WildCardField::default())),
                ..Default::default()
            }],
        }),
        lists: p.get::<Vec<RowExpr>>(b + 1)?,
        select_stmt_opts: Default::default(),
        distinct: Default::default(),
        from: Default::default(),
        where_: Default::default(),
        group_by: Default::default(),
        having: Default::default(),
        window_specs: Default::default(),
        order_by: Default::default(),
        limit: Default::default(),
        lock_info: Default::default(),
        table_hints: Default::default(),
        is_in_braces: Default::default(),
        with_before_braces: Default::default(),
        query_block_offset: Default::default(),
        select_into_opt: Default::default(),
        after_set_operator: Default::default(),
        with: Default::default(),
        as_view_schema: Default::default(),
        text: Text::default(),
    });
    if !p.is_nil(b + 2) {
        st.order_by = Some(p.get::<P<OrderByClause>>(b + 2)?);
    }
    if !p.is_nil(b + 3) {
        st.limit = Some(p.get::<P<Limit>>(b + 3)?);
    }
    if !p.is_nil(b + 4) {
        st.lock_info = Some(p.get::<P<SelectLockInfo>>(b + 4)?);
    }
    if !p.is_nil(b + 5) {
        st.select_into_opt = Some(p.get::<P<SelectIntoOption>>(b + 5)?);
    }
    Ok(Val::Stmt(Stmt::from(st)))
}

/// `SelectStmtWithClause: WithClause SelectStmt`
#[inline(always)]
fn r2013<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut sel = p.get::<P<SelectStmt>>(b + 1)?;
    sel.with = Some(p.get::<P<WithClause>>(b)?);
    Ok(Val::Stmt(Stmt::from(sel)))
}

/// `SelectStmtWithClause: WithClause SubSelect`
#[inline(always)]
fn r2014<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut sel: Option<Stmt> = Default::default();
    match p.get::<P<SubqueryExpr>>(b + 1)?.into_inner().query {
        ResultSet::Select(mut x) => {
            x.is_in_braces = true;
            x.with_before_braces = true;
            x.with = Some(p.get::<P<WithClause>>(b)?);
            sel = Some(Stmt::from(x));
        }
        ResultSet::SetOpr(mut x) => {
            x.is_in_braces = true;
            x.with = Some(p.get::<P<WithClause>>(b)?);
            sel = Some(Stmt::from(x));
        }
        _ => {}
    }
    Ok(sel.map_or(Val::None, Val::Stmt))
}

/// `WithClause: with recursive WithList`
#[inline(always)]
fn r2016<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut ws = p.get::<P<WithClause>>(b + 2)?;
    ws.is_recursive = true;
    for cte in &mut ws.ct_es {
        cte.is_recursive = true;
    }
    Ok(Val::WithClause(ws))
}

/// `WithList: WithList ',' CommonTableExpr`
#[inline(always)]
fn r2017<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut ws = p.get::<P<WithClause>>(b)?;
    ws.ct_es
        .push(p.get::<P<CommonTableExpression>>(b + 2)?.into_inner());
    Ok(Val::WithClause(ws))
}

/// `WithList: CommonTableExpr`
#[inline(always)]
fn r2018<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut ws = P::new(WithClause::default());
    ws.ct_es = Vec::new();
    ws.ct_es
        .push(p.get::<P<CommonTableExpression>>(b)?.into_inner());
    Ok(Val::WithClause(ws))
}

/// `CommonTableExpr: Identifier IdentListWithParenOpt as SubSelect`
#[inline(always)]
fn r2019<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut cte = P::new(CommonTableExpression::default());
    cte.name = p.ci(b)?;
    cte.col_name_list = p.get::<Vec<CiStr>>(b + 1)?;
    cte.query = Some(p.get::<P<SubqueryExpr>>(b + 3)?);
    Ok(Val::CommonTableExpression(cte))
}

/// `WindowClauseOptional: window WindowDefinitionList`
#[inline(always)]
fn r2022<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::WindowSpecList(p.get::<Vec<WindowSpec>>(b + 1)?))
}

/// `WindowDefinitionList: WindowDefinition`
#[inline(always)]
fn r2023<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::WindowSpecList(vec![p.get::<WindowSpec>(b)?]))
}

/// `WindowDefinitionList: WindowDefinitionList ',' WindowDefinition`
#[inline(always)]
fn r2024<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::WindowSpecList(pushed(
        p.get::<Vec<WindowSpec>>(b)?,
        p.get::<WindowSpec>(b + 2)?,
    )))
}

/// `WindowDefinition: WindowName as WindowSpec`
#[inline(always)]
fn r2025<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut spec = p.get::<WindowSpec>(b + 2)?;
    spec.name = p.get::<CiStr>(b)?;
    Ok(Val::WindowSpec(P::new(spec)))
}

/// `WindowName: Identifier`
#[inline(always)]
fn r2026<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::CiStr(p.ci(b)?))
}

/// `WindowSpec: '(' WindowSpecDetails ')'`
#[inline(always)]
fn r2027<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::WindowSpec(P::new(p.get::<WindowSpec>(b + 1)?)))
}

/// `WindowSpecDetails: OptExistingWindowName OptPartitionClause OptWindowOrderByClause OptWindowFrameClause`
#[inline(always)]
fn r2028<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut spec = WindowSpec {
        ref_: p.get::<CiStr>(b)?,
        ..Default::default()
    };
    if !p.is_nil(b + 1) {
        spec.partition_by = Some(p.get::<P<PartitionByClause>>(b + 1)?);
    }
    if !p.is_nil(b + 2) {
        spec.order_by = Some(p.get::<P<OrderByClause>>(b + 2)?);
    }
    if !p.is_nil(b + 3) {
        spec.frame = Some(p.get::<P<FrameClause>>(b + 3)?);
    }
    Ok(Val::WindowSpec(P::new(spec)))
}

/// `OptExistingWindowName: `
#[inline(always)]
fn r2029<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::CiStr(CiStr::default()))
}

/// `OptPartitionClause: partition by ByList`
#[inline(always)]
fn r2032<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::PartitionByClause(P::new(PartitionByClause {
        items: p.get::<Vec<ByItem>>(b + 2)?,
    })))
}

/// `OptWindowFrameClause: WindowFrameUnits WindowFrameExtent`
#[inline(always)]
fn r2036<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::FrameClause(P::new(FrameClause {
        type_: *p.peek::<FrameType>(b)?,
        extent: p.get::<FrameExtent>(b + 1)?,
    })))
}

/// `WindowFrameUnits: rows`
#[inline(always)]
fn r2037<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::FrameType(FrameType::Rows))
}

/// `WindowFrameUnits: rangeKwd`
#[inline(always)]
fn r2038<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::FrameType(FrameType::Ranges))
}

/// `WindowFrameUnits: groups`
#[inline(always)]
fn r2039<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::FrameType(FrameType::Groups))
}

/// `WindowFrameExtent: WindowFrameStart`
#[inline(always)]
fn r2040<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::FrameExtent(P::new(FrameExtent {
        start: p.get::<FrameBound>(b)?,
        end: FrameBound {
            type_: BoundType::CurrentRow,
            ..Default::default()
        },
    })))
}

/// `WindowFrameStart: unbounded preceding`
#[inline(always)]
fn r2042<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::FrameBound(P::new(FrameBound {
        type_: BoundType::Preceding,
        un_bounded: true,
        ..Default::default()
    })))
}

/// `WindowFrameStart: NumLiteral preceding`
#[inline(always)]
fn r2043<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut yy = Val::None;
    yy = Val::FrameBound(P::new(FrameBound {
        type_: BoundType::Preceding,
        expr: Some(Expr::from({
            let v = p.take(b);
            p.value_expr(v)?
        })),
        ..Default::default()
    }));
    Ok(yy)
}

/// `WindowFrameStart: paramMarker preceding`
#[inline(always)]
fn r2044<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::FrameBound(P::new(FrameBound {
        type_: BoundType::Preceding,
        expr: Some(Expr::from(ParamMarkerExpr::new(p.start_offset(b + 1)))),
        ..Default::default()
    })))
}

/// `WindowFrameStart: interval Expression TimeUnit preceding`
#[inline(always)]
fn r2045<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::FrameBound(P::new(FrameBound {
        type_: BoundType::Preceding,
        expr: Some(p.get::<Expr>(b + 1)?),
        unit: *p.peek::<TimeUnitType>(b + 2)?,
        ..Default::default()
    })))
}

/// `WindowFrameStart: current row`
#[inline(always)]
fn r2046<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::FrameBound(P::new(FrameBound {
        type_: BoundType::CurrentRow,
        ..Default::default()
    })))
}

/// `WindowFrameBetween: between WindowFrameBound and WindowFrameBound`
#[inline(always)]
fn r2047<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::FrameExtent(P::new(FrameExtent {
        start: p.get::<FrameBound>(b + 1)?,
        end: p.get::<FrameBound>(b + 3)?,
    })))
}

/// `WindowFrameBound: unbounded following`
#[inline(always)]
fn r2049<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::FrameBound(P::new(FrameBound {
        type_: BoundType::Following,
        un_bounded: true,
        ..Default::default()
    })))
}

/// `WindowFrameBound: NumLiteral following`
#[inline(always)]
fn r2050<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut yy = Val::None;
    yy = Val::FrameBound(P::new(FrameBound {
        type_: BoundType::Following,
        expr: Some(Expr::from({
            let v = p.take(b);
            p.value_expr(v)?
        })),
        ..Default::default()
    }));
    Ok(yy)
}

/// `WindowFrameBound: paramMarker following`
#[inline(always)]
fn r2051<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::FrameBound(P::new(FrameBound {
        type_: BoundType::Following,
        expr: Some(Expr::from(ParamMarkerExpr::new(p.start_offset(b + 1)))),
        ..Default::default()
    })))
}

/// `WindowFrameBound: interval Expression TimeUnit following`
#[inline(always)]
fn r2052<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::FrameBound(P::new(FrameBound {
        type_: BoundType::Following,
        expr: Some(p.get::<Expr>(b + 1)?),
        unit: *p.peek::<TimeUnitType>(b + 2)?,
        ..Default::default()
    })))
}

/// `OptWindowingClause: WindowingClause`
#[inline(always)]
fn r2054<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut spec = p.get::<WindowSpec>(b)?;
    Ok(Val::WindowSpecPtr(P::new(spec)))
}

/// `WindowNameOrSpec: WindowName`
#[inline(always)]
fn r2056<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::WindowSpec(P::new(WindowSpec {
        name: p.get::<CiStr>(b)?,
        only_alias: true,
        ..Default::default()
    })))
}

/// `WindowFuncCall: rowNumber '(' ')' WindowingClause`
#[inline(always)]
fn r2058<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Expr(Expr::from(P::new(WindowFuncExpr {
        name: p.ident(b)?,
        spec: p.get::<WindowSpec>(b + 3)?,
        ..Default::default()
    }))))
}

/// `WindowFuncCall: ntile '(' SimpleExpr ')' WindowingClause`
#[inline(always)]
fn r2063<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Expr(Expr::from(P::new(WindowFuncExpr {
        name: p.ident(b)?,
        args: vec![p.get::<Expr>(b + 2)?],
        spec: p.get::<WindowSpec>(b + 4)?,
        ..Default::default()
    }))))
}

/// `WindowFuncCall: lead '(' Expression OptLeadLagInfo ')' OptNullTreatment WindowingClause`
#[inline(always)]
fn r2064<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut args = vec![p.get::<Expr>(b + 2)?];
    if !p.is_nil(b + 3) {
        args.extend(p.get::<Vec<Expr>>(b + 3)?);
    }
    Ok(Val::Expr(Expr::from(P::new(WindowFuncExpr {
        name: p.ident(b)?,
        args: args,
        ignore_null: *p.peek::<bool>(b + 5)?,
        spec: p.get::<WindowSpec>(b + 6)?,
        ..Default::default()
    }))))
}

/// `WindowFuncCall: firstValue '(' Expression ')' OptNullTreatment WindowingClause`
#[inline(always)]
fn r2066<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Expr(Expr::from(P::new(WindowFuncExpr {
        name: p.ident(b)?,
        args: vec![p.get::<Expr>(b + 2)?],
        ignore_null: *p.peek::<bool>(b + 4)?,
        spec: p.get::<WindowSpec>(b + 5)?,
        ..Default::default()
    }))))
}

/// `WindowFuncCall: nthValue '(' Expression ',' SimpleExpr ')' OptFromFirstLast OptNullTreatment WindowingClause`
#[inline(always)]
fn r2068<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Expr(Expr::from(P::new(WindowFuncExpr {
        name: p.ident(b)?,
        args: vec![p.get::<Expr>(b + 2)?, p.get::<Expr>(b + 4)?],
        from_last: *p.peek::<bool>(b + 6)?,
        ignore_null: *p.peek::<bool>(b + 7)?,
        spec: p.get::<WindowSpec>(b + 8)?,
        ..Default::default()
    }))))
}

/// `OptLeadLagInfo: ',' NumLiteral OptLLDefault`
#[inline(always)]
fn r2070<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut args = vec![Expr::from({
        let v = p.take(b + 1);
        p.value_expr(v)?
    })];
    if !p.is_nil(b + 2) {
        args.push(p.get::<Expr>(b + 2)?);
    }
    Ok(Val::ExprList(args))
}

/// `OptLeadLagInfo: ',' paramMarker OptLLDefault`
#[inline(always)]
fn r2071<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut args = vec![Expr::from(ParamMarkerExpr::new(p.start_offset(b + 1)))];
    if !p.is_nil(b + 2) {
        args.push(p.get::<Expr>(b + 2)?);
    }
    Ok(Val::ExprList(args))
}

/// `TableRefsClause: TableRefs`
#[inline(always)]
fn r2080<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::TableRefsClause(P::new(TableRefsClause {
        table_refs: Some(p.get::<P<Join>>(b)?),
    })))
}

/// `TableRefs: EscapedTableRef`
#[inline(always)]
fn r2081<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Join(table_refs(p.get(b)?)))
}

/// `TableRefs: TableRefs ',' EscapedTableRef`
#[inline(always)]
fn r2082<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Join(P::new(Join {
        left: Some(p.get::<ResultSet>(b)?),
        right: Some(p.get::<ResultSet>(b + 2)?),
        tp: JoinType::CrossJoin,
        ..Default::default()
    })))
}

/// `TableFactor: TableName PartitionNameListOpt TableAsNameOpt AsOfClauseOpt IndexHintListOpt TableSampleOpt`
#[inline(always)]
fn r2087<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut tn = p.get::<P<TableName>>(b)?;
    tn.partition_names = p.get::<Vec<CiStr>>(b + 1)?;
    tn.index_hints = p.get::<Vec<IndexHint>>(b + 4)?;
    if !p.is_nil(b + 5) {
        tn.table_sample = Some(p.get::<P<TableSample>>(b + 5)?);
    }
    if !p.is_nil(b + 3) {
        tn.as_of = Some(p.get::<P<AsOfClause>>(b + 3)?);
    }
    Ok(Val::TableSource(P::new(TableSource {
        source: ResultSet::from(tn),
        as_name: p.get::<CiStr>(b + 2)?,
        lateral: Default::default(),
        column_names: Default::default(),
    })))
}

/// `TableFactor: SubSelect TableAsNameOpt`
#[inline(always)]
fn r2088<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut result_node = p.get::<P<SubqueryExpr>>(b)?.into_inner().query;
    Ok(Val::TableSource(P::new(TableSource {
        source: result_node,
        as_name: p.get::<CiStr>(b + 1)?,
        lateral: Default::default(),
        column_names: Default::default(),
    })))
}

/// `TableFactor: SubSelect TableAsName '(' IdentList ')'`
#[inline(always)]
fn r2089<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut result_node = p.get::<P<SubqueryExpr>>(b)?.into_inner().query;
    Ok(Val::TableSource(P::new(TableSource {
        source: result_node,
        as_name: p.get::<CiStr>(b + 1)?,
        column_names: p.get::<Vec<CiStr>>(b + 3)?,
        lateral: Default::default(),
    })))
}

/// `TableFactor: lateral SubSelect TableAsName IdentListWithParenOpt`
#[inline(always)]
fn r2090<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut result_node = p.get::<P<SubqueryExpr>>(b + 1)?.into_inner().query;
    let mut ts = P::new(TableSource {
        source: result_node,
        as_name: p.get::<CiStr>(b + 2)?,
        lateral: Default::default(),
        column_names: Default::default(),
    });
    ts.lateral = true;
    ts.column_names = p.get::<Vec<CiStr>>(b + 3)?;
    Ok(Val::TableSource(ts))
}

/// `TableFactor: '(' TableRefs ')'`
#[inline(always)]
fn r2091<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut j = p.get::<P<Join>>(b + 1)?;
    j.explicit_parens = true;
    Ok(Val::Join(j))
}

/// `TableAsName: as Identifier`
#[inline(always)]
fn r2099<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::CiStr(p.ci(b + 1)?))
}

/// `IndexHintType: use KeyOrIndex`
#[inline(always)]
fn r2100<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::IndexHintType(IndexHintType::Use))
}

/// `IndexHintType: ignore KeyOrIndex`
#[inline(always)]
fn r2101<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::IndexHintType(IndexHintType::Ignore))
}

/// `IndexHintType: force KeyOrIndex`
#[inline(always)]
fn r2102<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::IndexHintType(IndexHintType::Force))
}

/// `IndexHintScope: `
#[inline(always)]
fn r2103<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::IndexHintScope(IndexHintScope::Scan))
}

/// `IndexHintScope: forKwd join`
#[inline(always)]
fn r2104<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::IndexHintScope(IndexHintScope::Join))
}

/// `IndexHintScope: forKwd order by`
#[inline(always)]
fn r2105<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::IndexHintScope(IndexHintScope::OrderBy))
}

/// `IndexHintScope: forKwd group by`
#[inline(always)]
fn r2106<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::IndexHintScope(IndexHintScope::GroupBy))
}

/// `IndexHint: IndexHintType IndexHintScope '(' IndexNameList ')'`
#[inline(always)]
fn r2107<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::IndexHint(P::new(IndexHint {
        index_names: p.get::<Vec<CiStr>>(b + 3)?,
        hint_type: *p.peek::<IndexHintType>(b)?,
        hint_scope: *p.peek::<IndexHintScope>(b + 1)?,
    })))
}

/// `IndexNameList: `
#[inline(always)]
fn r2108<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut name_list: Vec<CiStr> = Default::default();
    Ok(Val::CiStrList(name_list))
}

/// `IndexHintList: IndexHint`
#[inline(always)]
fn r2113<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::IndexHintList(vec![
        p.get::<P<IndexHint>>(b)?.into_inner(),
    ]))
}

/// `IndexHintList: IndexHintList IndexHint`
#[inline(always)]
fn r2114<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::IndexHintList(pushed(
        p.get::<Vec<IndexHint>>(b)?,
        p.get::<P<IndexHint>>(b + 1)?.into_inner(),
    )))
}

/// `IndexHintListOpt: `
#[inline(always)]
fn r2115<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::IndexHintList(Vec::new()))
}

/// `JoinTable: TableRef CrossOpt TableRef`
#[inline(always)]
fn r2117<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let (left, right) = (p.get(b)?, p.get(b + 2)?);
    Ok(Val::Join(cross_join(p, left, right)?))
}

/// `JoinTable: TableRef CrossOpt TableRef on Expression`
#[inline(always)]
fn r2118<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut on = P::new(OnCondition {
        expr: p.get::<Expr>(b + 4)?,
    });
    Ok(Val::Join(P::new(Join {
        left: Some(p.get::<ResultSet>(b)?),
        right: Some(p.get::<ResultSet>(b + 2)?),
        tp: JoinType::CrossJoin,
        on: Some(on),
        ..Default::default()
    })))
}

/// `JoinTable: TableRef CrossOpt TableRef using '(' ColumnNameList ')'`
#[inline(always)]
fn r2119<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Join(P::new(Join {
        left: Some(p.get::<ResultSet>(b)?),
        right: Some(p.get::<ResultSet>(b + 2)?),
        tp: JoinType::CrossJoin,
        using: p.get::<Vec<ColumnName>>(b + 5)?,
        ..Default::default()
    })))
}

/// `JoinTable: TableRef JoinType OuterOpt join TableRef on Expression`
#[inline(always)]
fn r2120<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut on = P::new(OnCondition {
        expr: p.get::<Expr>(b + 6)?,
    });
    Ok(Val::Join(P::new(Join {
        left: Some(p.get::<ResultSet>(b)?),
        right: Some(p.get::<ResultSet>(b + 4)?),
        tp: *p.peek::<JoinType>(b + 1)?,
        on: Some(on),
        ..Default::default()
    })))
}

/// `JoinTable: TableRef JoinType OuterOpt join TableRef using '(' ColumnNameList ')'`
#[inline(always)]
fn r2121<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Join(P::new(Join {
        left: Some(p.get::<ResultSet>(b)?),
        right: Some(p.get::<ResultSet>(b + 4)?),
        tp: *p.peek::<JoinType>(b + 1)?,
        using: p.get::<Vec<ColumnName>>(b + 7)?,
        ..Default::default()
    })))
}

/// `JoinTable: TableRef natural join TableRef`
#[inline(always)]
fn r2122<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Join(P::new(Join {
        left: Some(p.get::<ResultSet>(b)?),
        right: Some(p.get::<ResultSet>(b + 3)?),
        natural_join: true,
        ..Default::default()
    })))
}

/// `JoinTable: TableRef natural JoinType OuterOpt join TableRef`
#[inline(always)]
fn r2123<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Join(P::new(Join {
        left: Some(p.get::<ResultSet>(b)?),
        right: Some(p.get::<ResultSet>(b + 5)?),
        tp: *p.peek::<JoinType>(b + 2)?,
        natural_join: true,
        ..Default::default()
    })))
}

/// `JoinTable: TableRef straightJoin TableRef`
#[inline(always)]
fn r2124<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Join(P::new(Join {
        left: Some(p.get::<ResultSet>(b)?),
        right: Some(p.get::<ResultSet>(b + 2)?),
        straight_join: true,
        ..Default::default()
    })))
}

/// `JoinTable: TableRef straightJoin TableRef on Expression`
#[inline(always)]
fn r2125<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut on = P::new(OnCondition {
        expr: p.get::<Expr>(b + 4)?,
    });
    Ok(Val::Join(P::new(Join {
        left: Some(p.get::<ResultSet>(b)?),
        right: Some(p.get::<ResultSet>(b + 2)?),
        straight_join: true,
        on: Some(on),
        ..Default::default()
    })))
}

/// `JoinTable: TableRef straightJoin TableRef using '(' ColumnNameList ')'`
#[inline(always)]
fn r2126<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Join(P::new(Join {
        left: Some(p.get::<ResultSet>(b)?),
        right: Some(p.get::<ResultSet>(b + 2)?),
        straight_join: true,
        using: p.get::<Vec<ColumnName>>(b + 5)?,
        ..Default::default()
    })))
}

/// `JoinType: left`
#[inline(always)]
fn r2127<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::JoinType(JoinType::LeftJoin))
}

/// `JoinType: right`
#[inline(always)]
fn r2128<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::JoinType(JoinType::RightJoin))
}

/// `JoinType: fullJoinType`
#[inline(always)]
fn r2129<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::JoinType(JoinType::FullJoin))
}

/// `LimitClause: limit LimitOption`
#[inline(always)]
fn r2136<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Limit(P::new(Limit {
        count: Expr::from(p.get::<ValueExpr>(b + 1)?),
        offset: Default::default(),
    })))
}

/// `LimitOption: LengthNum`
#[inline(always)]
fn r2137<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut yy = Val::None;
    yy = Val::ValueExpr({
        let v = p.take(b);
        p.value_expr(v)?
    });
    Ok(yy)
}

/// `LimitOption: paramMarker`
#[inline(always)]
fn r2138<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::ParamMarkerExpr(ParamMarkerExpr::new(
        p.start_offset(b),
    )))
}

/// `FetchFirstOpt: `
#[inline(always)]
fn r2143<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut yy = Val::None;
    yy = Val::ValueExpr({
        let v = Val::Uint64(1);
        p.value_expr(v)?
    });
    Ok(yy)
}

/// `SelectStmtLimit: limit LimitOption`
#[inline(always)]
fn r2145<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Limit(P::new(Limit {
        count: p.get::<Expr>(b + 1)?,
        offset: Default::default(),
    })))
}

/// `SelectStmtLimit: limit LimitOption ',' LimitOption`
#[inline(always)]
fn r2146<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Limit(P::new(Limit {
        offset: Some(p.get::<Expr>(b + 1)?),
        count: p.get::<Expr>(b + 3)?,
    })))
}

/// `SelectStmtLimit: limit LimitOption offset LimitOption`
#[inline(always)]
fn r2147<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Limit(P::new(Limit {
        offset: Some(p.get::<Expr>(b + 3)?),
        count: p.get::<Expr>(b + 1)?,
    })))
}

/// `SelectStmtLimit: fetch FirstOrNext FetchFirstOpt RowOrRows only`
#[inline(always)]
fn r2148<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Limit(P::new(Limit {
        count: p.get::<Expr>(b + 2)?,
        offset: Default::default(),
    })))
}

/// `SelectStmtOpt: TableOptimizerHints`
#[inline(always)]
fn r2151<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut opt = P::new(SelectStmtOpts::default());
    opt.sql_cache = true;
    opt.table_hints = p.get::<Vec<TableOptimizerHint>>(b)?;
    Ok(Val::SelectStmtOpts(opt))
}

/// `SelectStmtOpt: DistinctOpt`
#[inline(always)]
fn r2152<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut opt = P::new(SelectStmtOpts::default());
    opt.sql_cache = true;
    if *p.peek::<bool>(b)? {
        opt.distinct = true;
    } else {
        opt.distinct = false;
        opt.explicit_all = true;
    }
    Ok(Val::SelectStmtOpts(opt))
}

/// `SelectStmtOpt: Priority`
#[inline(always)]
fn r2153<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut opt = P::new(SelectStmtOpts::default());
    opt.sql_cache = true;
    opt.priority = *p.peek::<PriorityEnum>(b)?;
    Ok(Val::SelectStmtOpts(opt))
}

/// `SelectStmtOpt: sqlSmallResult`
#[inline(always)]
fn r2154<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut opt = P::new(SelectStmtOpts::default());
    opt.sql_cache = true;
    opt.sql_small_result = true;
    Ok(Val::SelectStmtOpts(opt))
}

/// `SelectStmtOpt: sqlBigResult`
#[inline(always)]
fn r2155<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut opt = P::new(SelectStmtOpts::default());
    opt.sql_cache = true;
    opt.sql_big_result = true;
    Ok(Val::SelectStmtOpts(opt))
}

/// `SelectStmtOpt: sqlBufferResult`
#[inline(always)]
fn r2156<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut opt = P::new(SelectStmtOpts::default());
    opt.sql_cache = true;
    opt.sql_buffer_result = true;
    Ok(Val::SelectStmtOpts(opt))
}

/// `SelectStmtOpt: SelectStmtSQLCache`
#[inline(always)]
fn r2157<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut opt = P::new(SelectStmtOpts::default());
    opt.sql_cache = *p.peek::<bool>(b)?;
    Ok(Val::SelectStmtOpts(opt))
}

/// `SelectStmtOpt: sqlCalcFoundRows`
#[inline(always)]
fn r2158<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut opt = P::new(SelectStmtOpts::default());
    opt.sql_cache = true;
    opt.calc_found_rows = true;
    Ok(Val::SelectStmtOpts(opt))
}

/// `SelectStmtOpt: straightJoin`
#[inline(always)]
fn r2159<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut opt = P::new(SelectStmtOpts::default());
    opt.sql_cache = true;
    opt.straight_join = true;
    Ok(Val::SelectStmtOpts(opt))
}

/// `SelectStmtOpts: `
#[inline(always)]
fn r2160<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut opt = P::new(SelectStmtOpts::default());
    opt.sql_cache = true;
    Ok(Val::SelectStmtOpts(opt))
}

/// `SelectStmtOptsList: SelectStmtOptsList SelectStmtOpt`
#[inline(always)]
fn r2162<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut opt = p.get::<P<SelectStmtOpts>>(b + 1)?;
    let opts = p.peek_mut::<P<SelectStmtOpts>>(b)?;
    if opts.table_hints.is_empty() {
        opts.table_hints = std::mem::take(&mut opt.table_hints);
    }
    opts.distinct |= opt.distinct;
    if opt.priority != PriorityEnum::NoPriority {
        opts.priority = opt.priority;
    }
    opts.sql_small_result |= opt.sql_small_result;
    opts.sql_big_result |= opt.sql_big_result;
    opts.sql_buffer_result |= opt.sql_buffer_result;
    opts.sql_cache &= opt.sql_cache;
    opts.calc_found_rows |= opt.calc_found_rows;
    opts.straight_join |= opt.straight_join;
    opts.explicit_all |= opt.explicit_all;
    if opts.distinct && opts.explicit_all {
        p.append_error(errs::ERR_WRONG_USAGE.with(&[Arg::S(b"ALL"), Arg::S(b"DISTINCT")]));
        return Err(Abort);
    }
    Ok(p.take(b))
}

/// `TableOptimizerHints: hintComment`
#[inline(always)]
fn r2164<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let at = p.lexer.line_col(p.lexer.last_hint);
    let (hints, warnings) = crate::hint::parse(p.ident_ref(b)?, p.sql_mode(), at);
    p.lexer.warns.extend(warnings);
    Ok(Val::TableOptimizerHintList(hints))
}

/// `SelectStmtFieldList: FieldList`
#[inline(always)]
fn r2169<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::FieldList(P::new(FieldList {
        fields: p.get::<Vec<SelectField>>(b)?,
    })))
}

/// `SelectInto: into ColumnNameOrUserVariableList`
#[inline(always)]
fn r2174<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::SelectIntoOption(P::new(SelectIntoOption {
        tp: SelectIntoType::Vars,
        vars: p.get::<Vec<ColumnNameOrUserVar>>(b + 1)?,
        ..Default::default()
    })))
}

/// `SelectInto: into outfile stringLit Fields Lines`
#[inline(always)]
fn r2175<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut x = P::new(SelectIntoOption {
        tp: SelectIntoType::Outfile,
        file_name: p.ident(b + 2)?,
        ..Default::default()
    });
    if !p.is_nil(b + 3) {
        x.fields_info = p.get_opt::<P<FieldsClause>>(b + 3)?;
    }
    if !p.is_nil(b + 4) {
        x.lines_info = p.get_opt::<P<LinesClause>>(b + 4)?;
    }
    Ok(Val::SelectIntoOption(x))
}

/// `SubSelect: '(' SelectStmt ')'`
#[inline(always)]
fn r2176<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    subquery(p, b)
}

/// `SelectLockOpt: forKwd update OfTablesOpt`
#[inline(always)]
fn r2181<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::SelectLockInfo(P::new(SelectLockInfo {
        lock_type: SelectLockType::ForUpdate,
        tables: p.get::<Vec<TableName>>(b + 2)?,
        ..Default::default()
    })))
}

/// `SelectLockOpt: forKwd share OfTablesOpt`
#[inline(always)]
fn r2182<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::SelectLockInfo(P::new(SelectLockInfo {
        lock_type: SelectLockType::ForShare,
        tables: p.get::<Vec<TableName>>(b + 2)?,
        ..Default::default()
    })))
}

/// `SelectLockOpt: forKwd update OfTablesOpt nowait`
#[inline(always)]
fn r2183<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::SelectLockInfo(P::new(SelectLockInfo {
        lock_type: SelectLockType::ForUpdateNoWait,
        tables: p.get::<Vec<TableName>>(b + 2)?,
        ..Default::default()
    })))
}

/// `SelectLockOpt: forKwd update OfTablesOpt wait NUM`
#[inline(always)]
fn r2184<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::SelectLockInfo(P::new(SelectLockInfo {
        lock_type: SelectLockType::ForUpdateWaitN,
        wait_sec: get_uint64_from_num(p.raw(b + 4)),
        tables: p.get::<Vec<TableName>>(b + 2)?,
    })))
}

/// `SelectLockOpt: forKwd share OfTablesOpt nowait`
#[inline(always)]
fn r2185<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::SelectLockInfo(P::new(SelectLockInfo {
        lock_type: SelectLockType::ForShareNoWait,
        tables: p.get::<Vec<TableName>>(b + 2)?,
        ..Default::default()
    })))
}

/// `SelectLockOpt: forKwd update OfTablesOpt skip locked`
#[inline(always)]
fn r2186<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::SelectLockInfo(P::new(SelectLockInfo {
        lock_type: SelectLockType::ForUpdateSkipLocked,
        tables: p.get::<Vec<TableName>>(b + 2)?,
        ..Default::default()
    })))
}

/// `SelectLockOpt: forKwd share OfTablesOpt skip locked`
#[inline(always)]
fn r2187<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::SelectLockInfo(P::new(SelectLockInfo {
        lock_type: SelectLockType::ForShareSkipLocked,
        tables: p.get::<Vec<TableName>>(b + 2)?,
        ..Default::default()
    })))
}

/// `SelectLockOpt: lock in share mode`
#[inline(always)]
fn r2188<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::SelectLockInfo(P::new(SelectLockInfo {
        lock_type: SelectLockType::ForShare,
        tables: Vec::new(),
        ..Default::default()
    })))
}

/// `OfTablesOpt: `
#[inline(always)]
fn r2189<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::TableNameList(Vec::new()))
}

/// `OfTablesOpt: of TableNameList`
#[inline(always)]
fn r2190<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::TableNameList(p.get::<Vec<TableName>>(b + 1)?))
}

/// `SetOprStmt: WithClause SetOprStmtWithLimitOrderBy`
#[inline(always)]
fn r2193<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut set_opr = p.get::<P<SetOprStmt>>(b + 1)?;
    set_opr.with = Some(p.get::<P<WithClause>>(b)?);
    Ok(Val::Stmt(Stmt::from(set_opr)))
}

/// `SetOprStmtWoutLimitOrderBy: SetOprClauseList SetOpr SelectStmt`
#[inline(always)]
fn r2195<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut selects = p.get::<Vec<SetOprNode>>(b)?;
    end_last_select(p, b + 1, &mut selects)?;
    let mut s = p.get::<P<SelectStmt>>(b + 2)?;
    let (limit, order_by) = (s.limit.take(), s.order_by.take());
    s.after_set_operator = p.get(b + 1)?;
    selects.push(SetOprNode::from(s));
    Ok(Val::Stmt(set_operation(selects, order_by, limit)))
}

/// `SetOprStmtWoutLimitOrderBy: SetOprClauseList SetOpr SubSelect`
#[inline(always)]
fn r2196<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let selects = with_last_subquery(p, b)?;
    Ok(Val::Stmt(set_operation(selects, None, None)))
}

/// `SetOprStmtWithLimitOrderBy: SetOprClauseList SetOpr SubSelect OrderBy`
#[inline(always)]
fn r2197<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let selects = with_last_subquery(p, b)?;
    Ok(Val::Stmt(set_operation(selects, Some(p.get(b + 3)?), None)))
}

/// `SetOprStmtWithLimitOrderBy: SetOprClauseList SetOpr SubSelect SelectStmtLimit`
#[inline(always)]
fn r2198<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let selects = with_last_subquery(p, b)?;
    Ok(Val::Stmt(set_operation(selects, None, Some(p.get(b + 3)?))))
}

/// `SetOprStmtWithLimitOrderBy: SetOprClauseList SetOpr SubSelect OrderBy SelectStmtLimit`
#[inline(always)]
fn r2199<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let selects = with_last_subquery(p, b)?;
    Ok(Val::Stmt(set_operation(
        selects,
        Some(p.get(b + 3)?),
        Some(p.get(b + 4)?),
    )))
}

/// `SetOprStmtWithLimitOrderBy: SubSelect OrderBy`
#[inline(always)]
fn r2200<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let selects = vec![operand(p.get(b)?, true)];
    Ok(Val::Stmt(set_operation(selects, Some(p.get(b + 1)?), None)))
}

/// `SetOprStmtWithLimitOrderBy: SubSelect SelectStmtLimit`
#[inline(always)]
fn r2201<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let selects = vec![operand(p.get(b)?, true)];
    Ok(Val::Stmt(set_operation(selects, None, Some(p.get(b + 1)?))))
}

/// `SetOprStmtWithLimitOrderBy: SubSelect OrderBy SelectStmtLimit`
#[inline(always)]
fn r2202<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let selects = vec![operand(p.get(b)?, true)];
    Ok(Val::Stmt(set_operation(
        selects,
        Some(p.get(b + 1)?),
        Some(p.get(b + 2)?),
    )))
}

/// `SetOprClauseList: SetOprClauseList SetOpr SetOprClause`
#[inline(always)]
fn r2204<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut selects = p.get::<Vec<SetOprNode>>(b)?;
    end_last_select(p, b + 1, &mut selects)?;
    let mut more = p.get::<Vec<SetOprNode>>(b + 2)?;
    let op = p.get::<Option<SetOprType>>(b + 1)?;
    match more.first_mut() {
        Some(SetOprNode::Select(x)) => x.after_set_operator = op,
        Some(SetOprNode::SetOprSelectList(x)) => x.after_set_operator = op,
        _ => {}
    }
    selects.append(&mut more);
    Ok(Val::SetOprNodeList(selects))
}

/// `SetOprClause: SelectStmt`
#[inline(always)]
fn r2205<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::SetOprNodeList(vec![SetOprNode::from(
        p.get::<P<SelectStmt>>(b)?,
    )]))
}

/// `SetOprClause: SubSelect`
#[inline(always)]
fn r2206<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::SetOprNodeList(vec![operand(p.get(b)?, false)]))
}

/// `SetOpr: union SetOprOpt`
#[inline(always)]
fn r2207<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut tp: SetOprType = Default::default();
    tp = SetOprType::Union;
    if !*nn!(bool::peek(p.raw(b + 1))) {
        tp = SetOprType::UnionAll;
    }
    Ok(Val::OptSetOprType(Some(tp)))
}

/// `SetOpr: except SetOprOpt`
#[inline(always)]
fn r2208<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut tp: SetOprType = Default::default();
    tp = SetOprType::Except;
    if !*nn!(bool::peek(p.raw(b + 1))) {
        tp = SetOprType::ExceptAll;
    }
    Ok(Val::OptSetOprType(Some(tp)))
}

/// `SetOpr: intersect SetOprOpt`
#[inline(always)]
fn r2209<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut tp: SetOprType = Default::default();
    tp = SetOprType::Intersect;
    if !*nn!(bool::peek(p.raw(b + 1))) {
        tp = SetOprType::IntersectAll;
    }
    Ok(Val::OptSetOprType(Some(tp)))
}

/// `SetStmt: set VariableAssignmentList`
#[inline(always)]
fn r2211<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(SetStmt {
        variables: p.get::<Vec<VariableAssignment>>(b + 1)?,
        ..Default::default()
    }))))
}

/// `SetStmt: set password EqOrAssignmentEq PasswordOpt`
#[inline(always)]
fn r2212<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(SetPwdStmt {
        password: p.ident(b + 3)?,
        ..Default::default()
    }))))
}

/// `SetStmt: set password EqOrAssignmentEq PasswordOpt retain current password`
#[inline(always)]
fn r2213<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(SetPwdStmt {
        password: p.ident(b + 3)?,
        retain_current_password: true,
        ..Default::default()
    }))))
}

/// `SetStmt: set password forKwd Username EqOrAssignmentEq PasswordOpt`
#[inline(always)]
fn r2214<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(SetPwdStmt {
        user: Some(p.get::<P<UserIdentity>>(b + 3)?),
        password: p.ident(b + 5)?,
        ..Default::default()
    }))))
}

/// `SetStmt: set password forKwd Username EqOrAssignmentEq PasswordOpt retain current password`
#[inline(always)]
fn r2215<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(SetPwdStmt {
        user: Some(p.get::<P<UserIdentity>>(b + 3)?),
        password: p.ident(b + 5)?,
        retain_current_password: true,
        ..Default::default()
    }))))
}

/// `SetStmt: set global transaction TransactionChars`
#[inline(always)]
fn r2216<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut vars = p.get::<Vec<VariableAssignment>>(b + 3)?;
    for v in &mut vars {
        v.is_global = true;
    }
    Ok(Val::Stmt(Stmt::from(P::new(SetStmt {
        variables: vars,
        ..Default::default()
    }))))
}

/// `SetStmt: set session transaction TransactionChars`
#[inline(always)]
fn r2217<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(SetStmt {
        variables: p.get::<Vec<VariableAssignment>>(b + 3)?,
        ..Default::default()
    }))))
}

/// `SetStmt: set transaction TransactionChars`
#[inline(always)]
fn r2218<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut variables = p.get::<Vec<VariableAssignment>>(b + 2)?;
    for v in &mut variables {
        if v.name == "tx_isolation" {
            // It is used for one transaction.
            v.name = Str::from_static("tx_isolation_one_shot");
        }
    }
    Ok(Val::Stmt(Stmt::from(P::new(SetStmt {
        variables,
        ..Default::default()
    }))))
}

/// `SetStmt: set config Identifier ConfigItemName EqOrAssignmentEq SetExpr`
#[inline(always)]
fn r2219<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(SetConfigStmt {
        type_: to_lower(p.ident_ref(b + 2)?),
        name: p.ident(b + 3)?,
        value: p.get::<Expr>(b + 5)?,
        instance: Default::default(),
        text: Text::default(),
    }))))
}

/// `SetStmt: set config stringLit ConfigItemName EqOrAssignmentEq SetExpr`
#[inline(always)]
fn r2220<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(SetConfigStmt {
        instance: p.ident(b + 2)?,
        name: p.ident(b + 3)?,
        value: p.get::<Expr>(b + 5)?,
        type_: Default::default(),
        text: Text::default(),
    }))))
}

/// `SetStmt: set sessionStates stringLit`
#[inline(always)]
fn r2221<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(SetSessionStatesStmt {
        session_states: p.ident(b + 2)?,
        ..Default::default()
    }))))
}

/// `SetStmt: set resource group ResourceGroupName`
#[inline(always)]
fn r2222<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(SetResourceGroupStmt {
        name: p.ci(b + 3)?,
        ..Default::default()
    }))))
}

/// `SetRoleStmt: set role SetRoleOpt`
#[inline(always)]
fn r2223<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(p.get::<P<SetRoleStmt>>(b + 2)?)))
}

/// `SetDefaultRoleStmt: set defaultKwd role SetDefaultRoleOpt to UsernameList`
#[inline(always)]
fn r2224<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut tmp = p.get::<P<SetRoleStmt>>(b + 3)?;
    Ok(Val::Stmt(Stmt::from(P::new(SetDefaultRoleStmt {
        set_role_opt: tmp.set_role_opt,
        role_list: tmp.into_inner().role_list,
        user_list: p.get::<Vec<UserIdentity>>(b + 5)?,
        ..Default::default()
    }))))
}

/// `SetDefaultRoleOpt: none`
#[inline(always)]
fn r2225<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::SetRoleStmt(P::new(SetRoleStmt {
        set_role_opt: SetRoleStmtType::None,
        role_list: Vec::new(),
        ..Default::default()
    })))
}

/// `SetDefaultRoleOpt: all`
#[inline(always)]
fn r2226<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::SetRoleStmt(P::new(SetRoleStmt {
        set_role_opt: SetRoleStmtType::All,
        role_list: Vec::new(),
        ..Default::default()
    })))
}

/// `SetDefaultRoleOpt: RolenameList`
#[inline(always)]
fn r2227<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::SetRoleStmt(P::new(SetRoleStmt {
        set_role_opt: SetRoleStmtType::Regular,
        role_list: p.get::<Vec<RoleIdentity>>(b)?,
        ..Default::default()
    })))
}

/// `SetRoleOpt: all except RolenameList`
#[inline(always)]
fn r2228<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::SetRoleStmt(P::new(SetRoleStmt {
        set_role_opt: SetRoleStmtType::AllExcept,
        role_list: p.get::<Vec<RoleIdentity>>(b + 2)?,
        ..Default::default()
    })))
}

/// `SetRoleOpt: defaultKwd`
#[inline(always)]
fn r2230<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::SetRoleStmt(P::new(SetRoleStmt {
        set_role_opt: SetRoleStmtType::Default,
        role_list: Vec::new(),
        ..Default::default()
    })))
}

/// `TransactionChars: TransactionChar`
#[inline(always)]
fn r2231<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut yy = Val::None;
    if !p.is_nil(b) {
        yy = p.take(b);
    } else {
        yy = Val::VariableAssignmentList(Vec::new());
    }
    Ok(yy)
}

/// `TransactionChars: TransactionChars ',' TransactionChar`
#[inline(always)]
fn r2232<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut yy = Val::None;
    if !p.is_nil(b + 2) {
        let mut var_assigns = p.get::<Vec<VariableAssignment>>(b + 2)?;
        yy = Val::VariableAssignmentList(extended(
            p.get::<Vec<VariableAssignment>>(b)?,
            var_assigns,
        ));
    } else {
        yy = p.take(b);
    }
    Ok(yy)
}

/// `TransactionChar: isolation level IsolationLevel`
#[inline(always)]
fn r2233<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut var_assigns = Vec::new();
    let mut expr = {
        let v = Val::Str(p.ident(b + 2)?);
        p.value_expr(v)?
    };
    var_assigns.push(VariableAssignment {
        name: Str::from_static("tx_isolation"),
        value: Expr::from(expr),
        is_system: true,
        is_instance: Default::default(),
        is_global: Default::default(),
        extend_value: Default::default(),
    });
    Ok(Val::VariableAssignmentList(var_assigns))
}

/// `TransactionChar: read write`
#[inline(always)]
fn r2234<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut var_assigns = Vec::new();
    let mut expr = {
        let v = Val::Str(Str::from_static("0"));
        p.value_expr(v)?
    };
    var_assigns.push(VariableAssignment {
        name: Str::from_static("tx_read_only"),
        value: Expr::from(expr),
        is_system: true,
        is_instance: Default::default(),
        is_global: Default::default(),
        extend_value: Default::default(),
    });
    Ok(Val::VariableAssignmentList(var_assigns))
}

/// `TransactionChar: read only`
#[inline(always)]
fn r2235<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut var_assigns = Vec::new();
    let mut expr = {
        let v = Val::Str(Str::from_static("1"));
        p.value_expr(v)?
    };
    var_assigns.push(VariableAssignment {
        name: Str::from_static("tx_read_only"),
        value: Expr::from(expr),
        is_system: true,
        is_instance: Default::default(),
        is_global: Default::default(),
        extend_value: Default::default(),
    });
    Ok(Val::VariableAssignmentList(var_assigns))
}

/// `TransactionChar: read only AsOfClause`
#[inline(always)]
fn r2236<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut var_assigns = Vec::new();
    let mut asof = p.get::<P<AsOfClause>>(b + 2)?;
    {
        var_assigns.push(VariableAssignment {
            name: Str::from_static("tx_read_ts"),
            value: asof.into_inner().ts_expr,
            is_system: true,
            is_instance: Default::default(),
            is_global: Default::default(),
            extend_value: Default::default(),
        });
    }
    Ok(Val::VariableAssignmentList(var_assigns))
}

/// `IsolationLevel: repeatable read`
#[inline(always)]
fn r2237<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Ident("REPEATABLE-READ".as_bytes()))
}

/// `IsolationLevel: read committed`
#[inline(always)]
fn r2238<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Ident("READ-COMMITTED".as_bytes()))
}

/// `IsolationLevel: read uncommitted`
#[inline(always)]
fn r2239<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Ident("READ-UNCOMMITTED".as_bytes()))
}

/// `IsolationLevel: serializable`
#[inline(always)]
fn r2240<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Ident("SERIALIZABLE".as_bytes()))
}

/// `SetExpr: on`
#[inline(always)]
fn r2241<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut yy = Val::None;
    yy = Val::Expr(Expr::from({
        let v = Val::Str(Str::from_static("ON"));
        p.value_expr(v)?
    }));
    Ok(yy)
}

/// `SetExpr: binaryType`
#[inline(always)]
fn r2242<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut yy = Val::None;
    yy = Val::Expr(Expr::from({
        let v = Val::Str(Str::from_static("BINARY"));
        p.value_expr(v)?
    }));
    Ok(yy)
}

/// `VariableName: Identifier '.' Identifier`
#[inline(always)]
fn r2247<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Str(concat(&[
        bytes(&(concat(&[bytes(p.ident_ref(b)?), bytes(".")]))),
        bytes(p.ident_ref(b + 2)?),
    ])))
}

/// `ConfigItemName: Identifier '-' ConfigItemName`
#[inline(always)]
fn r2250<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Str(concat(&[
        bytes(&(concat(&[bytes(p.ident_ref(b)?), bytes("-")]))),
        bytes(p.ident_ref(b + 2)?),
    ])))
}

/// `VariableAssignment: VariableName EqOrAssignmentEq SetExpr`
#[inline(always)]
fn r2251<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::VariableAssignment(P::new(VariableAssignment {
        name: p.ident(b)?,
        value: p.get::<Expr>(b + 2)?,
        is_system: true,
        is_instance: Default::default(),
        is_global: Default::default(),
        extend_value: Default::default(),
    })))
}

/// `VariableAssignment: global VariableName EqOrAssignmentEq SetExpr`
#[inline(always)]
fn r2252<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::VariableAssignment(P::new(VariableAssignment {
        name: p.ident(b + 1)?,
        value: p.get::<Expr>(b + 3)?,
        is_global: true,
        is_system: true,
        is_instance: Default::default(),
        extend_value: Default::default(),
    })))
}

/// `VariableAssignment: instance VariableName EqOrAssignmentEq SetExpr`
#[inline(always)]
fn r2253<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::VariableAssignment(P::new(VariableAssignment {
        name: p.ident(b + 1)?,
        value: p.get::<Expr>(b + 3)?,
        is_instance: true,
        is_system: true,
        is_global: Default::default(),
        extend_value: Default::default(),
    })))
}

/// `VariableAssignment: session VariableName EqOrAssignmentEq SetExpr`
#[inline(always)]
fn r2254<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::VariableAssignment(P::new(VariableAssignment {
        name: p.ident(b + 1)?,
        value: p.get::<Expr>(b + 3)?,
        is_system: true,
        is_instance: Default::default(),
        is_global: Default::default(),
        extend_value: Default::default(),
    })))
}

/// `VariableAssignment: doubleAtIdentifier EqOrAssignmentEq SetExpr`
#[inline(always)]
fn r2256<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut v = to_lower(p.ident_ref(b)?);
    let mut is_global: bool = Default::default();
    let mut is_instance: bool = Default::default();
    if has_prefix(&v, "@@global.") {
        is_global = true;
        v = trim_prefix(&v, "@@global.");
    } else if has_prefix(&v, "@@instance.") {
        is_instance = true;
        v = trim_prefix(&v, "@@instance.");
    } else if has_prefix(&v, "@@session.") {
        v = trim_prefix(&v, "@@session.");
    } else if has_prefix(&v, "@@local.") {
        v = trim_prefix(&v, "@@local.");
    } else if has_prefix(&v, "@@") {
        v = trim_prefix(&v, "@@");
    }
    Ok(Val::VariableAssignment(P::new(VariableAssignment {
        name: v,
        value: p.get::<Expr>(b + 2)?,
        is_global: is_global,
        is_instance: is_instance,
        is_system: true,
        extend_value: Default::default(),
    })))
}

/// `VariableAssignment: singleAtIdentifier EqOrAssignmentEq Expression`
#[inline(always)]
fn r2257<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut v = p.ident(b)?;
    v = trim_prefix(&v, "@");
    Ok(Val::VariableAssignment(P::new(VariableAssignment {
        name: v,
        value: p.get::<Expr>(b + 2)?,
        is_instance: Default::default(),
        is_global: Default::default(),
        is_system: Default::default(),
        extend_value: Default::default(),
    })))
}

/// `VariableAssignment: names CharsetName`
#[inline(always)]
fn r2258<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut yy = Val::None;
    yy = Val::VariableAssignment(P::new(VariableAssignment {
        name: Str::from_static("SetNAMES"),
        value: Expr::from({
            let v = Val::Str(p.ident(b + 1)?);
            value_expr_with(v, "", "")?
        }),
        is_instance: Default::default(),
        is_global: Default::default(),
        is_system: Default::default(),
        extend_value: Default::default(),
    }));
    Ok(yy)
}

/// `VariableAssignment: names CharsetName collate StringName`
#[inline(always)]
fn r2260<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut yy = Val::None;
    yy = Val::VariableAssignment(P::new(VariableAssignment {
        name: Str::from_static("SetNAMES"),
        value: Expr::from({
            let v = Val::Str(p.ident(b + 1)?);
            value_expr_with(v, "", "")?
        }),
        extend_value: Some({
            let v = Val::Str(p.ident(b + 3)?);
            value_expr_with(v, "", "")?
        }),
        is_instance: Default::default(),
        is_global: Default::default(),
        is_system: Default::default(),
    }));
    Ok(yy)
}

/// `VariableAssignment: names defaultKwd`
#[inline(always)]
fn r2261<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut v = P::new(DefaultExpr::default());
    Ok(Val::VariableAssignment(P::new(VariableAssignment {
        name: Str::from_static("SetNAMES"),
        value: Expr::from(v),
        is_instance: Default::default(),
        is_global: Default::default(),
        is_system: Default::default(),
        extend_value: Default::default(),
    })))
}

/// `VariableAssignment: CharsetKw CharsetNameOrDefault`
#[inline(always)]
fn r2262<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::VariableAssignment(P::new(VariableAssignment {
        name: Str::from_static("SetCharset"),
        value: p.get::<Expr>(b + 1)?,
        is_instance: Default::default(),
        is_global: Default::default(),
        is_system: Default::default(),
        extend_value: Default::default(),
    })))
}

/// `CharsetNameOrDefault: CharsetName`
#[inline(always)]
fn r2263<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut yy = Val::None;
    yy = Val::Expr(Expr::from({
        let v = Val::Str(p.ident(b)?);
        value_expr_with(v, "", "")?
    }));
    Ok(yy)
}

/// `CharsetName: StringName`
#[inline(always)]
fn r2265<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    match charset::supported_name(p.ident_ref(b)?) {
        Ok(s) => Ok(Val::Str(Str::from_static(s))),
        Err(_) => {
            p.append_error(errs::ERR_UNKNOWN_CHARACTER_SET.with(&[Arg::S(p.ident_ref(b)?)]));
            Err(Abort)
        }
    }
}

/// `CharsetName: binaryType`
#[inline(always)]
fn r2266<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Ident("binary".as_bytes()))
}

/// `CollationName: StringName`
#[inline(always)]
fn r2267<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    match charset::collation_by_name(p.ident_ref(b)?) {
        Ok(s) => Ok(Val::Str(Str::from_static(s))),
        Err(e) => {
            p.append_error(e);
            Err(Abort)
        }
    }
}

/// `VariableAssignmentList: VariableAssignment`
#[inline(always)]
fn r2269<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::VariableAssignmentList(vec![
        p.get::<P<VariableAssignment>>(b)?.into_inner(),
    ]))
}

/// `VariableAssignmentList: VariableAssignmentList ',' VariableAssignment`
#[inline(always)]
fn r2270<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::VariableAssignmentList(pushed(
        p.get::<Vec<VariableAssignment>>(b)?,
        p.get::<P<VariableAssignment>>(b + 2)?.into_inner(),
    )))
}

/// `SystemVariable: doubleAtIdentifier`
#[inline(always)]
fn r2273<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut v = to_lower(p.ident_ref(b)?);
    let mut is_global: bool = Default::default();
    let mut is_instance: bool = Default::default();
    let mut explicit_scope = true;
    if has_prefix(&v, "@@global.") {
        is_global = true;
        v = trim_prefix(&v, "@@global.");
    } else if has_prefix(&v, "@@instance.") {
        is_instance = true;
        v = trim_prefix(&v, "@@instance.");
    } else if has_prefix(&v, "@@session.") {
        v = trim_prefix(&v, "@@session.");
    } else if has_prefix(&v, "@@local.") {
        v = trim_prefix(&v, "@@local.");
    } else if has_prefix(&v, "@@") {
        v = trim_prefix(&v, "@@");
        explicit_scope = false;
    }
    Ok(Val::Expr(Expr::from(P::new(VariableExpr {
        name: v,
        is_global: is_global,
        is_instance: is_instance,
        is_system: true,
        explicit_scope: explicit_scope,
        ..Default::default()
    }))))
}

/// `UserVariable: singleAtIdentifier`
#[inline(always)]
fn r2274<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut v = p.ident(b)?;
    v = trim_prefix(&v, "@");
    Ok(Val::Expr(Expr::from(P::new(VariableExpr {
        name: v,
        is_global: false,
        is_system: false,
        ..Default::default()
    }))))
}

/// `Username: StringName`
#[inline(always)]
fn r2275<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::UserIdentity(P::new(UserIdentity {
        username: p.ident(b)?,
        hostname: Str::from_static("%"),
        ..Default::default()
    })))
}

/// `Username: StringName '@' StringName`
#[inline(always)]
fn r2276<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::UserIdentity(P::new(UserIdentity {
        username: p.ident(b)?,
        hostname: to_lower(p.ident_ref(b + 2)?),
        ..Default::default()
    })))
}

/// `Username: StringName singleAtIdentifier`
#[inline(always)]
fn r2277<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::UserIdentity(P::new(UserIdentity {
        username: p.ident(b)?,
        hostname: to_lower(&trim_prefix(p.ident_ref(b + 1)?, "@")),
        ..Default::default()
    })))
}

/// `UsernameList: Username`
#[inline(always)]
fn r2279<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::UserIdentityList(vec![
        p.get::<P<UserIdentity>>(b)?.into_inner(),
    ]))
}

/// `UsernameList: UsernameList ',' Username`
#[inline(always)]
fn r2280<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::UserIdentityList(pushed(
        p.get::<Vec<UserIdentity>>(b)?,
        p.get::<P<UserIdentity>>(b + 2)?.into_inner(),
    )))
}

/// `RolenameComposed: StringName '@' StringName`
#[inline(always)]
fn r2296<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::RoleIdentity(P::new(RoleIdentity {
        username: p.ident(b)?,
        hostname: to_lower(p.ident_ref(b + 2)?),
    })))
}

/// `RolenameComposed: StringName singleAtIdentifier`
#[inline(always)]
fn r2297<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::RoleIdentity(P::new(RoleIdentity {
        username: p.ident(b)?,
        hostname: to_lower(&trim_prefix(p.ident_ref(b + 1)?, "@")),
    })))
}

/// `RolenameWithoutIdent: stringLit`
#[inline(always)]
fn r2298<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::RoleIdentity(P::new(RoleIdentity {
        username: p.ident(b)?,
        hostname: Str::from_static("%"),
    })))
}

/// `RolenameList: Rolename`
#[inline(always)]
fn r2302<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::RoleIdentityList(vec![
        p.get::<P<RoleIdentity>>(b)?.into_inner(),
    ]))
}

/// `RolenameList: RolenameList ',' Rolename`
#[inline(always)]
fn r2303<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::RoleIdentityList(pushed(
        p.get::<Vec<RoleIdentity>>(b)?,
        p.get::<P<RoleIdentity>>(b + 2)?.into_inner(),
    )))
}

/// `AdminStmtLimitOpt: limit LengthNum`
#[inline(always)]
fn r2304<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::LimitSimple(P::new(LimitSimple {
        offset: 0,
        count: *p.peek::<u64>(b + 1)?,
    })))
}

/// `AdminStmtLimitOpt: limit LengthNum ',' LengthNum`
#[inline(always)]
fn r2305<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::LimitSimple(P::new(LimitSimple {
        offset: *p.peek::<u64>(b + 1)?,
        count: *p.peek::<u64>(b + 3)?,
    })))
}

/// `AdminStmtLimitOpt: limit LengthNum offset LengthNum`
#[inline(always)]
fn r2306<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::LimitSimple(P::new(LimitSimple {
        offset: *p.peek::<u64>(b + 3)?,
        count: *p.peek::<u64>(b + 1)?,
    })))
}

/// `BDRRole: primary`
#[inline(always)]
fn r2307<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::BDRRole(BDRRole::Primary))
}

/// `BDRRole: secondary`
#[inline(always)]
fn r2308<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::BDRRole(BDRRole::Secondary))
}

/// `AdminStmt: admin show ddl`
#[inline(always)]
fn r2309<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(AdminStmt {
        tp: AdminStmtType::ShowDDL,
        ..Default::default()
    }))))
}

/// `AdminStmt: admin show ddl jobs WhereClauseOptional`
#[inline(always)]
fn r2310<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut stmt = P::new(AdminStmt {
        tp: AdminStmtType::ShowDDLJobs,
        ..Default::default()
    });
    if !p.is_nil(b + 4) {
        stmt.where_ = Some(p.get::<Expr>(b + 4)?);
    }
    Ok(Val::Stmt(Stmt::from(stmt)))
}

/// `AdminStmt: admin show ddl jobs Int64Num WhereClauseOptional`
#[inline(always)]
fn r2311<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut stmt = P::new(AdminStmt {
        tp: AdminStmtType::ShowDDLJobs,
        job_number: *p.peek::<i64>(b + 4)?,
        ..Default::default()
    });
    if !p.is_nil(b + 5) {
        stmt.where_ = Some(p.get::<Expr>(b + 5)?);
    }
    Ok(Val::Stmt(Stmt::from(stmt)))
}

/// `AdminStmt: admin show TableName next_row_id`
#[inline(always)]
fn r2312<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(AdminStmt {
        tp: AdminStmtType::ShowNextRowID,
        tables: vec![p.get::<P<TableName>>(b + 2)?.into_inner()],
        ..Default::default()
    }))))
}

/// `AdminStmt: admin check tableKwd TableNameList`
#[inline(always)]
fn r2313<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(AdminStmt {
        tp: AdminStmtType::CheckTable,
        tables: p.get::<Vec<TableName>>(b + 3)?,
        ..Default::default()
    }))))
}

/// `AdminStmt: admin check index TableName Identifier`
#[inline(always)]
fn r2314<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(AdminStmt {
        tp: AdminStmtType::CheckIndex,
        tables: vec![p.get::<P<TableName>>(b + 3)?.into_inner()],
        index: p.ident(b + 4)?,
        ..Default::default()
    }))))
}

/// `AdminStmt: admin recover index TableName Identifier`
#[inline(always)]
fn r2315<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(AdminStmt {
        tp: AdminStmtType::RecoverIndex,
        tables: vec![p.get::<P<TableName>>(b + 3)?.into_inner()],
        index: p.ident(b + 4)?,
        ..Default::default()
    }))))
}

/// `AdminStmt: admin create workload snapshot`
#[inline(always)]
fn r2316<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(AdminStmt {
        tp: AdminStmtType::WorkloadRepoCreate,
        ..Default::default()
    }))))
}

/// `AdminStmt: admin cleanup index TableName Identifier`
#[inline(always)]
fn r2317<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(AdminStmt {
        tp: AdminStmtType::CleanupIndex,
        tables: vec![p.get::<P<TableName>>(b + 3)?.into_inner()],
        index: p.ident(b + 4)?,
        ..Default::default()
    }))))
}

/// `AdminStmt: admin check index TableName Identifier HandleRangeList`
#[inline(always)]
fn r2318<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(AdminStmt {
        tp: AdminStmtType::CheckIndexRange,
        tables: vec![p.get::<P<TableName>>(b + 3)?.into_inner()],
        index: p.ident(b + 4)?,
        handle_ranges: p.get::<Vec<HandleRange>>(b + 5)?,
        ..Default::default()
    }))))
}

/// `AdminStmt: admin checksum tableKwd TableNameList`
#[inline(always)]
fn r2319<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(AdminStmt {
        tp: AdminStmtType::ChecksumTable,
        tables: p.get::<Vec<TableName>>(b + 3)?,
        ..Default::default()
    }))))
}

/// `AdminStmt: admin cancel ddl jobs NumList`
#[inline(always)]
fn r2320<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(AdminStmt {
        tp: AdminStmtType::CancelDDLJobs,
        job_ids: p.get::<Vec<i64>>(b + 4)?,
        ..Default::default()
    }))))
}

/// `AdminStmt: admin pause ddl jobs NumList`
#[inline(always)]
fn r2321<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(AdminStmt {
        tp: AdminStmtType::PauseDDLJobs,
        job_ids: p.get::<Vec<i64>>(b + 4)?,
        ..Default::default()
    }))))
}

/// `AdminStmt: admin resume ddl jobs NumList`
#[inline(always)]
fn r2322<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(AdminStmt {
        tp: AdminStmtType::ResumeDDLJobs,
        job_ids: p.get::<Vec<i64>>(b + 4)?,
        ..Default::default()
    }))))
}

/// `AdminStmt: admin show ddl job queries NumList`
#[inline(always)]
fn r2323<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(AdminStmt {
        tp: AdminStmtType::ShowDDLJobQueries,
        job_ids: p.get::<Vec<i64>>(b + 5)?,
        ..Default::default()
    }))))
}

/// `AdminStmt: admin show ddl job queries AdminStmtLimitOpt`
#[inline(always)]
fn r2324<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut ret = P::new(AdminStmt {
        tp: AdminStmtType::ShowDDLJobQueriesWithRange,
        ..Default::default()
    });
    ret.limit_simple.count = p.peek::<P<LimitSimple>>(b + 5)?.count;
    ret.limit_simple.offset = p.peek::<P<LimitSimple>>(b + 5)?.offset;
    Ok(Val::Stmt(Stmt::from(ret)))
}

/// `AdminStmt: admin show slow AdminShowSlow`
#[inline(always)]
fn r2325<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(AdminStmt {
        tp: AdminStmtType::ShowSlow,
        show_slow: Some(p.get::<P<ShowSlow>>(b + 3)?),
        ..Default::default()
    }))))
}

/// `AdminStmt: admin reload exprPushdownBlacklist`
#[inline(always)]
fn r2326<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(AdminStmt {
        tp: AdminStmtType::ReloadExprPushdownBlacklist,
        ..Default::default()
    }))))
}

/// `AdminStmt: admin reload optRuleBlacklist`
#[inline(always)]
fn r2327<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(AdminStmt {
        tp: AdminStmtType::ReloadOptRuleBlacklist,
        ..Default::default()
    }))))
}

/// `AdminStmt: admin plugins enable PluginNameList`
#[inline(always)]
fn r2328<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(AdminStmt {
        tp: AdminStmtType::PluginEnable,
        plugins: p.get::<Vec<Str>>(b + 3)?,
        ..Default::default()
    }))))
}

/// `AdminStmt: admin plugins disable PluginNameList`
#[inline(always)]
fn r2329<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(AdminStmt {
        tp: AdminStmtType::PluginDisable,
        plugins: p.get::<Vec<Str>>(b + 3)?,
        ..Default::default()
    }))))
}

/// `AdminStmt: admin cleanup tableKwd lock TableNameList`
#[inline(always)]
fn r2330<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(CleanupTableLockStmt {
        tables: p.get::<Vec<TableName>>(b + 4)?,
        ..Default::default()
    }))))
}

/// `AdminStmt: admin repair tableKwd TableName CreateTableStmt`
#[inline(always)]
fn r2331<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(RepairTableStmt {
        table: p.get::<P<TableName>>(b + 3)?,
        create_stmt: p.get::<P<CreateTableStmt>>(b + 4)?,
        text: Text::default(),
    }))))
}

/// `AdminStmt: admin repair affinity tableKwd group Identifier ForceOpt`
#[inline(always)]
fn r2332<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(
        RepairAffinityTableGroupStmt {
            group_name: p.ci(b + 5)?,
            force: *p.peek::<bool>(b + 6)?,
            ..Default::default()
        },
    ))))
}

/// `AdminStmt: admin flush bindings`
#[inline(always)]
fn r2333<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(AdminStmt {
        tp: AdminStmtType::FlushBindings,
        ..Default::default()
    }))))
}

/// `AdminStmt: admin capture bindings`
#[inline(always)]
fn r2334<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(AdminStmt {
        tp: AdminStmtType::CaptureBindings,
        ..Default::default()
    }))))
}

/// `AdminStmt: admin evolve bindings`
#[inline(always)]
fn r2335<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(AdminStmt {
        tp: AdminStmtType::EvolveBindings,
        ..Default::default()
    }))))
}

/// `AdminStmt: admin reload bindings`
#[inline(always)]
fn r2336<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(AdminStmt {
        tp: AdminStmtType::ReloadBindings,
        ..Default::default()
    }))))
}

/// `AdminStmt: admin reload cluster bindings`
#[inline(always)]
fn r2337<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(AdminStmt {
        tp: AdminStmtType::ReloadClusterBindings,
        ..Default::default()
    }))))
}

/// `AdminStmt: admin reload statsExtended`
#[inline(always)]
fn r2338<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(AdminStmt {
        tp: AdminStmtType::ReloadStatistics,
        ..Default::default()
    }))))
}

/// `AdminStmt: admin flush StatementScope planCache`
#[inline(always)]
fn r2340<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(AdminStmt {
        tp: AdminStmtType::FlushPlanCache,
        statement_scope: *p.peek::<StatementScope>(b + 2)?,
        ..Default::default()
    }))))
}

/// `AdminStmt: admin set bdr role BDRRole`
#[inline(always)]
fn r2341<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(AdminStmt {
        tp: AdminStmtType::SetBDRRole,
        bdr_role: *p.peek::<BDRRole>(b + 4)?,
        ..Default::default()
    }))))
}

/// `AdminStmt: admin show bdr role`
#[inline(always)]
fn r2342<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(AdminStmt {
        tp: AdminStmtType::ShowBDRRole,
        ..Default::default()
    }))))
}

/// `AdminStmt: admin unset bdr role`
#[inline(always)]
fn r2343<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(AdminStmt {
        tp: AdminStmtType::UnsetBDRRole,
        ..Default::default()
    }))))
}

/// `AdminStmt: admin alter ddl jobs Int64Num AlterJobOptionList`
#[inline(always)]
fn r2344<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(AdminStmt {
        tp: AdminStmtType::AlterDDLJob,
        job_number: *p.peek::<i64>(b + 4)?,
        alter_job_options: p.get::<Vec<AlterJobOption>>(b + 5)?,
        ..Default::default()
    }))))
}

/// `AlterJobOptionList: AlterJobOption`
#[inline(always)]
fn r2345<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::AlterJobOptionList(vec![
        p.get::<P<AlterJobOption>>(b)?.into_inner(),
    ]))
}

/// `AlterJobOptionList: AlterJobOptionList ',' AlterJobOption`
#[inline(always)]
fn r2346<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::AlterJobOptionList(pushed(
        p.get::<Vec<AlterJobOption>>(b)?,
        p.get::<P<AlterJobOption>>(b + 2)?.into_inner(),
    )))
}

/// `AlterJobOption: identifier eq SignedLiteral`
#[inline(always)]
fn r2347<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::AlterJobOption(P::new(AlterJobOption {
        name: to_lower(p.ident_ref(b)?),
        value: p.get::<Expr>(b + 2)?,
    })))
}

/// `AdminShowSlow: recent NUM`
#[inline(always)]
fn r2348<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::ShowSlow(P::new(ShowSlow {
        tp: ShowSlowType::Recent,
        count: get_uint64_from_num(p.raw(b + 1)),
        ..Default::default()
    })))
}

/// `AdminShowSlow: top NUM`
#[inline(always)]
fn r2349<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::ShowSlow(P::new(ShowSlow {
        tp: ShowSlowType::Top,
        kind: ShowSlowKind::Default,
        count: get_uint64_from_num(p.raw(b + 1)),
    })))
}

/// `AdminShowSlow: top internal NUM`
#[inline(always)]
fn r2350<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::ShowSlow(P::new(ShowSlow {
        tp: ShowSlowType::Top,
        kind: ShowSlowKind::Internal,
        count: get_uint64_from_num(p.raw(b + 2)),
    })))
}

/// `AdminShowSlow: top all NUM`
#[inline(always)]
fn r2351<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::ShowSlow(P::new(ShowSlow {
        tp: ShowSlowType::Top,
        kind: ShowSlowKind::All,
        count: get_uint64_from_num(p.raw(b + 2)),
    })))
}

/// `HandleRangeList: HandleRange`
#[inline(always)]
fn r2352<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::HandleRangeList(vec![p.get::<HandleRange>(b)?]))
}

/// `HandleRangeList: HandleRangeList ',' HandleRange`
#[inline(always)]
fn r2353<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::HandleRangeList(pushed(
        p.get::<Vec<HandleRange>>(b)?,
        p.get::<HandleRange>(b + 2)?,
    )))
}

/// `HandleRange: '(' Int64Num ',' Int64Num ')'`
#[inline(always)]
fn r2354<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::HandleRange(P::new(HandleRange {
        begin: *p.peek::<i64>(b + 1)?,
        end: *p.peek::<i64>(b + 3)?,
    })))
}

/// `NumList: Int64Num`
#[inline(always)]
fn r2355<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Int64List(vec![*p.peek::<i64>(b)?]))
}

/// `NumList: NumList ',' Int64Num`
#[inline(always)]
fn r2356<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Int64List(pushed(
        p.get::<Vec<i64>>(b)?,
        *p.peek::<i64>(b + 2)?,
    )))
}

/// `ShowStmt: show ShowTargetFilterable ShowLikeOrWhereOpt`
#[inline(always)]
fn r2357<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let s = p.get::<P<ShowStmt>>(b + 1)?;
    show_filter(p, b + 2, s)
}

/// `ShowStmt: show materialized views ShowDatabaseNameOpt ShowLikeOrWhereOpt`
#[inline(always)]
fn r2358<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let s = ShowStmt {
        tp: ShowStmtType::MaterializedViews,
        db_name: p.ident(b + 3)?,
        ..Default::default()
    };
    show_filter(p, b + 4, P::new(s))
}

/// `ShowStmt: show materialized view logs ShowDatabaseNameOpt ShowLikeOrWhereOpt`
#[inline(always)]
fn r2359<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let s = ShowStmt {
        tp: ShowStmtType::MaterializedViewLogs,
        db_name: p.ident(b + 4)?,
        ..Default::default()
    };
    show_filter(p, b + 5, P::new(s))
}

/// `ShowStmt: show materialized view TableName identifier`
#[inline(always)]
fn r2360<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    if !(equal_fold(p.ident_ref(b + 4)?, "remain_logs")) {
        let e = p.errorf("syntax error: expected REMAIN_LOGS", &[]);
        p.append_error(e);
        return Err(Abort);
    }
    Ok(Val::Stmt(Stmt::from(P::new(ShowStmt {
        tp: ShowStmtType::MaterializedViewRemainLogs,
        table: Some(p.get::<P<TableName>>(b + 3)?),
        ..Default::default()
    }))))
}

/// `ShowStmt: show materialized view log on TableName identifier`
#[inline(always)]
fn r2361<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    if !(equal_fold(p.ident_ref(b + 6)?, "wait_purge")) {
        let e = p.errorf("syntax error: expected WAIT_PURGE", &[]);
        p.append_error(e);
        return Err(Abort);
    }
    Ok(Val::Stmt(Stmt::from(P::new(ShowStmt {
        tp: ShowStmtType::MaterializedViewLogWaitPurge,
        table: Some(p.get::<P<TableName>>(b + 5)?),
        ..Default::default()
    }))))
}

/// `ShowStmt: show create tableKwd TableName`
#[inline(always)]
fn r2362<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(ShowStmt {
        tp: ShowStmtType::CreateTable,
        table: Some(p.get::<P<TableName>>(b + 3)?),
        ..Default::default()
    }))))
}

/// `ShowStmt: show create view TableName`
#[inline(always)]
fn r2363<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(ShowStmt {
        tp: ShowStmtType::CreateView,
        table: Some(p.get::<P<TableName>>(b + 3)?),
        ..Default::default()
    }))))
}

/// `ShowStmt: show create materialized view TableName`
#[inline(always)]
fn r2364<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(ShowStmt {
        tp: ShowStmtType::CreateMaterializedView,
        table: Some(p.get::<P<TableName>>(b + 4)?),
        ..Default::default()
    }))))
}

/// `ShowStmt: show create materialized view log on TableName`
#[inline(always)]
fn r2365<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(ShowStmt {
        tp: ShowStmtType::CreateMaterializedViewLog,
        table: Some(p.get::<P<TableName>>(b + 6)?),
        ..Default::default()
    }))))
}

/// `ShowStmt: show create database IfNotExists DBName`
#[inline(always)]
fn r2366<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(ShowStmt {
        tp: ShowStmtType::CreateDatabase,
        if_not_exists: *p.peek::<bool>(b + 3)?,
        db_name: p.ident(b + 4)?,
        ..Default::default()
    }))))
}

/// `ShowStmt: show create sequence TableName`
#[inline(always)]
fn r2367<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(ShowStmt {
        tp: ShowStmtType::CreateSequence,
        table: Some(p.get::<P<TableName>>(b + 3)?),
        ..Default::default()
    }))))
}

/// `ShowStmt: show create placement policy PolicyName`
#[inline(always)]
fn r2368<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(ShowStmt {
        tp: ShowStmtType::CreatePlacementPolicy,
        db_name: p.ident(b + 4)?,
        ..Default::default()
    }))))
}

/// `ShowStmt: show create resource group ResourceGroupName`
#[inline(always)]
fn r2369<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(ShowStmt {
        tp: ShowStmtType::CreateResourceGroup,
        resource_group_name: p.ident(b + 4)?,
        ..Default::default()
    }))))
}

/// `ShowStmt: show create affinity tableKwd group Identifier`
#[inline(always)]
fn r2370<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(ShowStmt {
        tp: ShowStmtType::CreateAffinityTableGroup,
        affinity_table_group_name: p.ident(b + 5)?,
        ..Default::default()
    }))))
}

/// `ShowStmt: show affinity tableKwd group status Identifier WhereClauseOptional`
#[inline(always)]
fn r2371<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut stmt = P::new(ShowStmt {
        tp: ShowStmtType::AffinityTableGroupStatus,
        affinity_table_group_name: p.ident(b + 5)?,
        ..Default::default()
    });
    if !p.is_nil(b + 6) {
        stmt.where_ = Some(p.get::<Expr>(b + 6)?);
    }
    Ok(Val::Stmt(Stmt::from(stmt)))
}

/// `ShowStmt: show create user Username`
#[inline(always)]
fn r2372<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(ShowStmt {
        tp: ShowStmtType::CreateUser,
        user: Some(p.get::<P<UserIdentity>>(b + 3)?),
        ..Default::default()
    }))))
}

/// `ShowStmt: show masking policies forKwd TableName WhereClauseOptional`
#[inline(always)]
fn r2373<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut stmt = P::new(ShowStmt {
        tp: ShowStmtType::MaskingPolicies,
        table: Some(p.get::<P<TableName>>(b + 4)?),
        ..Default::default()
    });
    if !p.is_nil(b + 5) {
        stmt.where_ = Some(p.get::<Expr>(b + 5)?);
    }
    Ok(Val::Stmt(Stmt::from(stmt)))
}

/// `ShowStmt: show tableKwd TableName PartitionNameListOpt regions WhereClauseOptional`
#[inline(always)]
fn r2374<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut stmt = P::new(ShowStmt {
        tp: ShowStmtType::Regions,
        table: Some(p.get::<P<TableName>>(b + 2)?),
        ..Default::default()
    });
    nn!(stmt.table.as_mut()).partition_names = p.get::<Vec<CiStr>>(b + 3)?;
    if !p.is_nil(b + 5) {
        stmt.where_ = Some(p.get::<Expr>(b + 5)?);
    }
    Ok(Val::Stmt(Stmt::from(stmt)))
}

/// `ShowStmt: show tableKwd TableName next_row_id`
#[inline(always)]
fn r2375<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(ShowStmt {
        tp: ShowStmtType::TableNextRowId,
        table: Some(p.get::<P<TableName>>(b + 2)?),
        ..Default::default()
    }))))
}

/// `ShowStmt: show tableKwd TableName PartitionNameListOpt index Identifier regions WhereClauseOptional`
#[inline(always)]
fn r2376<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut stmt = P::new(ShowStmt {
        tp: ShowStmtType::Regions,
        table: Some(p.get::<P<TableName>>(b + 2)?),
        index_name: p.ci(b + 5)?,
        ..Default::default()
    });
    nn!(stmt.table.as_mut()).partition_names = p.get::<Vec<CiStr>>(b + 3)?;
    if !p.is_nil(b + 7) {
        stmt.where_ = Some(p.get::<Expr>(b + 7)?);
    }
    Ok(Val::Stmt(Stmt::from(stmt)))
}

/// `ShowStmt: show grants`
#[inline(always)]
fn r2377<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(ShowStmt {
        tp: ShowStmtType::Grants,
        ..Default::default()
    }))))
}

/// `ShowStmt: show grants forKwd Username UsingRoles`
#[inline(always)]
fn r2378<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut yy = Val::None;
    if !p.is_nil(b + 4) {
        yy = Val::Stmt(Stmt::from(P::new(ShowStmt {
            tp: ShowStmtType::Grants,
            user: Some(p.get::<P<UserIdentity>>(b + 3)?),
            roles: p.get::<Vec<RoleIdentity>>(b + 4)?,
            ..Default::default()
        })));
    } else {
        yy = Val::Stmt(Stmt::from(P::new(ShowStmt {
            tp: ShowStmtType::Grants,
            user: Some(p.get::<P<UserIdentity>>(b + 3)?),
            roles: Vec::new(),
            ..Default::default()
        })));
    }
    Ok(yy)
}

/// `ShowStmt: show master status`
#[inline(always)]
fn r2379<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(ShowStmt {
        tp: ShowStmtType::MasterStatus,
        ..Default::default()
    }))))
}

/// `ShowStmt: show binaryType log status`
#[inline(always)]
fn r2380<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(ShowStmt {
        tp: ShowStmtType::BinlogStatus,
        ..Default::default()
    }))))
}

/// `ShowStmt: show Replica status`
#[inline(always)]
fn r2381<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(ShowStmt {
        tp: ShowStmtType::ReplicaStatus,
        ..Default::default()
    }))))
}

/// `ShowStmt: show OptFull processlist`
#[inline(always)]
fn r2382<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(ShowStmt {
        tp: ShowStmtType::ProcessList,
        full: *p.peek::<bool>(b + 1)?,
        ..Default::default()
    }))))
}

/// `ShowStmt: show profiles`
#[inline(always)]
fn r2383<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(ShowStmt {
        tp: ShowStmtType::Profiles,
        ..Default::default()
    }))))
}

/// `ShowStmt: show profile ShowProfileTypesOpt ShowProfileArgsOpt SelectStmtLimitOpt`
#[inline(always)]
fn r2384<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut v = P::new(ShowStmt {
        tp: ShowStmtType::Profile,
        ..Default::default()
    });
    if !p.is_nil(b + 2) {
        v.show_profile_types = p.get::<Vec<i64>>(b + 2)?;
    }
    if !p.is_nil(b + 3) {
        v.show_profile_args = p.get::<Option<i64>>(b + 3)?;
    }
    if !p.is_nil(b + 4) {
        v.show_profile_limit = Some(p.get::<P<Limit>>(b + 4)?);
    }
    Ok(Val::Stmt(Stmt::from(v)))
}

/// `ShowStmt: show privileges`
#[inline(always)]
fn r2385<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(ShowStmt {
        tp: ShowStmtType::Privileges,
        ..Default::default()
    }))))
}

/// `ShowStmt: show builtins`
#[inline(always)]
fn r2386<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(ShowStmt {
        tp: ShowStmtType::Builtins,
        ..Default::default()
    }))))
}

/// `ShowStmt: show placement forKwd ShowPlacementTarget`
#[inline(always)]
fn r2387<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(p.get::<P<ShowStmt>>(b + 3)?)))
}

/// `ShowStmt: show ShowImportJobTarget Int64Num`
#[inline(always)]
fn r2388<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut v = *p.peek::<i64>(b + 2)?;
    Ok(Val::Stmt(Stmt::from(P::new(ShowStmt {
        tp: ShowStmtType::ImportJobs,
        import_job_id: Some(v),
        raw_import_job: *p.peek::<bool>(b + 1)?,
        ..Default::default()
    }))))
}

/// `ShowStmt: show distribution job Int64Num`
#[inline(always)]
fn r2389<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut v = *p.peek::<i64>(b + 3)?;
    Ok(Val::Stmt(Stmt::from(P::new(ShowStmt {
        tp: ShowStmtType::DistributionJobs,
        distribution_job_id: Some(v),
        ..Default::default()
    }))))
}

/// `ShowStmt: show create procedure TableName`
#[inline(always)]
fn r2390<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(ShowStmt {
        tp: ShowStmtType::CreateProcedure,
        procedure: Some(p.get::<P<TableName>>(b + 3)?),
        ..Default::default()
    }))))
}

/// `ShowStmt: show tableKwd TableName PartitionNameListOpt distributions WhereClauseOptional`
#[inline(always)]
fn r2391<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut stmt = P::new(ShowStmt {
        tp: ShowStmtType::Distributions,
        table: Some(p.get::<P<TableName>>(b + 2)?),
        ..Default::default()
    });
    nn!(stmt.table.as_mut()).partition_names = p.get::<Vec<CiStr>>(b + 3)?;
    if !p.is_nil(b + 5) {
        stmt.where_ = Some(p.get::<Expr>(b + 5)?);
    }
    Ok(Val::Stmt(Stmt::from(stmt)))
}

/// `ShowPlacementTarget: DatabaseSym DBName`
#[inline(always)]
fn r2392<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::ShowStmt(P::new(ShowStmt {
        tp: ShowStmtType::PlacementForDatabase,
        db_name: p.ident(b + 1)?,
        ..Default::default()
    })))
}

/// `ShowPlacementTarget: tableKwd TableName`
#[inline(always)]
fn r2393<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::ShowStmt(P::new(ShowStmt {
        tp: ShowStmtType::PlacementForTable,
        table: Some(p.get::<P<TableName>>(b + 1)?),
        ..Default::default()
    })))
}

/// `ShowPlacementTarget: tableKwd TableName partition Identifier`
#[inline(always)]
fn r2394<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::ShowStmt(P::new(ShowStmt {
        tp: ShowStmtType::PlacementForPartition,
        table: Some(p.get::<P<TableName>>(b + 1)?),
        partition: p.ci(b + 3)?,
        ..Default::default()
    })))
}

/// `ShowProfileTypes: ShowProfileType`
#[inline(always)]
fn r2397<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::IntList(vec![*p.peek::<i64>(b)?]))
}

/// `ShowProfileTypes: ShowProfileTypes ',' ShowProfileType`
#[inline(always)]
fn r2398<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut l = p.get::<Vec<i64>>(b)?;
    l.push(*p.peek::<i64>(b + 2)?);
    Ok(Val::IntList(l))
}

/// `ShowProfileType: memory`
#[inline(always)]
fn r2400<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Int(2))
}

/// `ShowProfileType: block io`
#[inline(always)]
fn r2401<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Int(3))
}

/// `ShowProfileType: context switchesSym`
#[inline(always)]
fn r2402<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Int(4))
}

/// `ShowProfileType: pageSym faultsSym`
#[inline(always)]
fn r2403<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Int(5))
}

/// `ShowProfileType: ipc`
#[inline(always)]
fn r2404<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Int(6))
}

/// `ShowProfileType: swaps`
#[inline(always)]
fn r2405<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Int(7))
}

/// `ShowProfileType: source`
#[inline(always)]
fn r2406<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Int(8))
}

/// `ShowProfileType: all`
#[inline(always)]
fn r2407<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Int(9))
}

/// `ShowProfileArgsOpt: forKwd query Int64Num`
#[inline(always)]
fn r2409<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut v = *p.peek::<i64>(b + 2)?;
    Ok(Val::OptInt64(Some(v)))
}

/// `UsingRoles: using RolenameList`
#[inline(always)]
fn r2411<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::RoleIdentityList(p.get::<Vec<RoleIdentity>>(b + 1)?))
}

/// `ShowTargetFilterable: storage engines`
#[inline(always)]
fn r2417<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::ShowStmt(P::new(ShowStmt {
        tp: ShowStmtType::Engines,
        ..Default::default()
    })))
}

/// `ShowTargetFilterable: storageClass transitions`
#[inline(always)]
fn r2419<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::ShowStmt(P::new(ShowStmt {
        tp: ShowStmtType::StorageClassTransitions,
        ..Default::default()
    })))
}

/// `ShowTargetFilterable: databases`
#[inline(always)]
fn r2420<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::ShowStmt(P::new(ShowStmt {
        tp: ShowStmtType::Databases,
        ..Default::default()
    })))
}

/// `ShowTargetFilterable: config`
#[inline(always)]
fn r2421<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::ShowStmt(P::new(ShowStmt {
        tp: ShowStmtType::Config,
        ..Default::default()
    })))
}

/// `ShowTargetFilterable: CharsetKw`
#[inline(always)]
fn r2422<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::ShowStmt(P::new(ShowStmt {
        tp: ShowStmtType::Charset,
        ..Default::default()
    })))
}

/// `ShowTargetFilterable: OptFull tables ShowDatabaseNameOpt`
#[inline(always)]
fn r2423<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::ShowStmt(P::new(ShowStmt {
        tp: ShowStmtType::Tables,
        db_name: p.ident(b + 2)?,
        full: *p.peek::<bool>(b)?,
        ..Default::default()
    })))
}

/// `ShowTargetFilterable: open tables ShowDatabaseNameOpt`
#[inline(always)]
fn r2424<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::ShowStmt(P::new(ShowStmt {
        tp: ShowStmtType::OpenTables,
        db_name: p.ident(b + 2)?,
        ..Default::default()
    })))
}

/// `ShowTargetFilterable: tableKwd status ShowDatabaseNameOpt`
#[inline(always)]
fn r2425<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::ShowStmt(P::new(ShowStmt {
        tp: ShowStmtType::TableStatus,
        db_name: p.ident(b + 2)?,
        ..Default::default()
    })))
}

/// `ShowTargetFilterable: ShowIndexKwd FromOrIn TableName`
#[inline(always)]
fn r2426<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::ShowStmt(P::new(ShowStmt {
        tp: ShowStmtType::Index,
        table: Some(p.get::<P<TableName>>(b + 2)?),
        ..Default::default()
    })))
}

/// `ShowTargetFilterable: ShowIndexKwd FromOrIn Identifier FromOrIn Identifier`
#[inline(always)]
fn r2427<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut show = P::new(ShowStmt {
        tp: ShowStmtType::Index,
        table: Some(P::new(TableName {
            name: p.ci(b + 2)?,
            schema: p.ci(b + 4)?,
            ..Default::default()
        })),
        ..Default::default()
    });
    Ok(Val::ShowStmt(show))
}

/// `ShowTargetFilterable: OptFull FieldsOrColumns ShowTableAliasOpt ShowDatabaseNameOpt`
#[inline(always)]
fn r2428<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::ShowStmt(P::new(ShowStmt {
        tp: ShowStmtType::Columns,
        table: Some(p.get::<P<TableName>>(b + 2)?),
        db_name: p.ident(b + 3)?,
        full: *p.peek::<bool>(b)?,
        ..Default::default()
    })))
}

/// `ShowTargetFilterable: extended OptFull FieldsOrColumns ShowTableAliasOpt ShowDatabaseNameOpt`
#[inline(always)]
fn r2429<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::ShowStmt(P::new(ShowStmt {
        tp: ShowStmtType::Columns,
        table: Some(p.get::<P<TableName>>(b + 3)?),
        db_name: p.ident(b + 4)?,
        full: *p.peek::<bool>(b + 1)?,
        extended: true,
        ..Default::default()
    })))
}

/// `ShowTargetFilterable: builtinCount '(' '*' ')' warnings`
#[inline(always)]
fn r2430<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::ShowStmt(P::new(ShowStmt {
        tp: ShowStmtType::Warnings,
        count_warnings_or_errors: true,
        ..Default::default()
    })))
}

/// `ShowTargetFilterable: warnings SelectStmtLimit`
#[inline(always)]
fn r2431<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::ShowStmt(P::new(ShowStmt {
        tp: ShowStmtType::Warnings,
        show_profile_limit: Some(p.get::<P<Limit>>(b + 1)?),
        ..Default::default()
    })))
}

/// `ShowTargetFilterable: warnings`
#[inline(always)]
fn r2432<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::ShowStmt(P::new(ShowStmt {
        tp: ShowStmtType::Warnings,
        ..Default::default()
    })))
}

/// `ShowTargetFilterable: builtinCount '(' '*' ')' identSQLErrors`
#[inline(always)]
fn r2433<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::ShowStmt(P::new(ShowStmt {
        tp: ShowStmtType::Errors,
        count_warnings_or_errors: true,
        ..Default::default()
    })))
}

/// `ShowTargetFilterable: identSQLErrors SelectStmtLimit`
#[inline(always)]
fn r2434<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::ShowStmt(P::new(ShowStmt {
        tp: ShowStmtType::Errors,
        show_profile_limit: Some(p.get::<P<Limit>>(b + 1)?),
        ..Default::default()
    })))
}

/// `ShowTargetFilterable: identSQLErrors`
#[inline(always)]
fn r2435<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::ShowStmt(P::new(ShowStmt {
        tp: ShowStmtType::Errors,
        ..Default::default()
    })))
}

/// `ShowTargetFilterable: GlobalScope variables`
#[inline(always)]
fn r2436<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::ShowStmt(P::new(ShowStmt {
        tp: ShowStmtType::Variables,
        global_scope: *p.peek::<bool>(b)?,
        ..Default::default()
    })))
}

/// `ShowTargetFilterable: GlobalScope status`
#[inline(always)]
fn r2437<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::ShowStmt(P::new(ShowStmt {
        tp: ShowStmtType::Status,
        global_scope: *p.peek::<bool>(b)?,
        ..Default::default()
    })))
}

/// `ShowTargetFilterable: GlobalScope bindings`
#[inline(always)]
fn r2438<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::ShowStmt(P::new(ShowStmt {
        tp: ShowStmtType::Bindings,
        global_scope: *p.peek::<bool>(b)?,
        ..Default::default()
    })))
}

/// `ShowTargetFilterable: collation`
#[inline(always)]
fn r2439<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::ShowStmt(P::new(ShowStmt {
        tp: ShowStmtType::Collation,
        ..Default::default()
    })))
}

/// `ShowTargetFilterable: triggers ShowDatabaseNameOpt`
#[inline(always)]
fn r2440<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::ShowStmt(P::new(ShowStmt {
        tp: ShowStmtType::Triggers,
        db_name: p.ident(b + 1)?,
        ..Default::default()
    })))
}

/// `ShowTargetFilterable: bindingCache status`
#[inline(always)]
fn r2441<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::ShowStmt(P::new(ShowStmt {
        tp: ShowStmtType::BindingCacheStatus,
        ..Default::default()
    })))
}

/// `ShowTargetFilterable: procedure status`
#[inline(always)]
fn r2442<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::ShowStmt(P::new(ShowStmt {
        tp: ShowStmtType::ProcedureStatus,
        ..Default::default()
    })))
}

/// `ShowTargetFilterable: function status`
#[inline(always)]
fn r2443<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::ShowStmt(P::new(ShowStmt {
        tp: ShowStmtType::FunctionStatus,
        ..Default::default()
    })))
}

/// `ShowTargetFilterable: events ShowDatabaseNameOpt`
#[inline(always)]
fn r2444<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::ShowStmt(P::new(ShowStmt {
        tp: ShowStmtType::Events,
        db_name: p.ident(b + 1)?,
        ..Default::default()
    })))
}

/// `ShowTargetFilterable: plugins`
#[inline(always)]
fn r2445<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::ShowStmt(P::new(ShowStmt {
        tp: ShowStmtType::Plugins,
        ..Default::default()
    })))
}

/// `ShowTargetFilterable: sessionStates`
#[inline(always)]
fn r2446<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::ShowStmt(P::new(ShowStmt {
        tp: ShowStmtType::SessionStates,
        ..Default::default()
    })))
}

/// `ShowTargetFilterable: statsExtended`
#[inline(always)]
fn r2447<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::ShowStmt(P::new(ShowStmt {
        tp: ShowStmtType::StatsExtended,
        ..Default::default()
    })))
}

/// `ShowTargetFilterable: statsMeta`
#[inline(always)]
fn r2448<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::ShowStmt(P::new(ShowStmt {
        tp: ShowStmtType::StatsMeta,
        table: Some(P::new(TableName {
            name: CiStr::from_static("STATS_META"),
            schema: CiStr::from_static("mysql"),
            ..Default::default()
        })),
        ..Default::default()
    })))
}

/// `ShowTargetFilterable: statsHistograms`
#[inline(always)]
fn r2449<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::ShowStmt(P::new(ShowStmt {
        tp: ShowStmtType::StatsHistograms,
        table: Some(P::new(TableName {
            name: CiStr::from_static("STATS_HISTOGRAMS"),
            schema: CiStr::from_static("mysql"),
            ..Default::default()
        })),
        ..Default::default()
    })))
}

/// `ShowTargetFilterable: statsTopN`
#[inline(always)]
fn r2450<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::ShowStmt(P::new(ShowStmt {
        tp: ShowStmtType::StatsTopN,
        ..Default::default()
    })))
}

/// `ShowTargetFilterable: statsBuckets`
#[inline(always)]
fn r2451<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::ShowStmt(P::new(ShowStmt {
        tp: ShowStmtType::StatsBuckets,
        table: Some(P::new(TableName {
            name: CiStr::from_static("STATS_BUCKETS"),
            schema: CiStr::from_static("mysql"),
            ..Default::default()
        })),
        ..Default::default()
    })))
}

/// `ShowTargetFilterable: statsHealthy`
#[inline(always)]
fn r2452<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::ShowStmt(P::new(ShowStmt {
        tp: ShowStmtType::StatsHealthy,
        ..Default::default()
    })))
}

/// `ShowTargetFilterable: statsLocked`
#[inline(always)]
fn r2453<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::ShowStmt(P::new(ShowStmt {
        tp: ShowStmtType::StatsLocked,
        table: Some(P::new(TableName {
            name: CiStr::from_static("STATS_TABLE_LOCKED"),
            schema: CiStr::from_static("mysql"),
            ..Default::default()
        })),
        ..Default::default()
    })))
}

/// `ShowTargetFilterable: histogramsInFlight`
#[inline(always)]
fn r2454<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::ShowStmt(P::new(ShowStmt {
        tp: ShowStmtType::HistogramsInFlight,
        ..Default::default()
    })))
}

/// `ShowTargetFilterable: columnStatsUsage`
#[inline(always)]
fn r2455<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::ShowStmt(P::new(ShowStmt {
        tp: ShowStmtType::ColumnStatsUsage,
        ..Default::default()
    })))
}

/// `ShowTargetFilterable: affinity`
#[inline(always)]
fn r2456<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::ShowStmt(P::new(ShowStmt {
        tp: ShowStmtType::Affinity,
        ..Default::default()
    })))
}

/// `ShowTargetFilterable: affinity tableKwd AffinityTableGroupsKwd`
#[inline(always)]
fn r2457<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::ShowStmt(P::new(ShowStmt {
        tp: ShowStmtType::AffinityTableGroups,
        ..Default::default()
    })))
}

/// `ShowTargetFilterable: analyze status`
#[inline(always)]
fn r2458<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::ShowStmt(P::new(ShowStmt {
        tp: ShowStmtType::AnalyzeStatus,
        ..Default::default()
    })))
}

/// `ShowTargetFilterable: backups`
#[inline(always)]
fn r2459<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::ShowStmt(P::new(ShowStmt {
        tp: ShowStmtType::Backups,
        ..Default::default()
    })))
}

/// `ShowTargetFilterable: restores`
#[inline(always)]
fn r2460<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::ShowStmt(P::new(ShowStmt {
        tp: ShowStmtType::Restores,
        ..Default::default()
    })))
}

/// `ShowTargetFilterable: placement`
#[inline(always)]
fn r2461<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::ShowStmt(P::new(ShowStmt {
        tp: ShowStmtType::Placement,
        ..Default::default()
    })))
}

/// `ShowTargetFilterable: placement labels`
#[inline(always)]
fn r2462<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::ShowStmt(P::new(ShowStmt {
        tp: ShowStmtType::PlacementLabels,
        ..Default::default()
    })))
}

/// `ShowTargetFilterable: importKwd groups`
#[inline(always)]
fn r2463<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::ShowStmt(P::new(ShowStmt {
        tp: ShowStmtType::ImportGroups,
        ..Default::default()
    })))
}

/// `ShowTargetFilterable: importKwd group stringLit`
#[inline(always)]
fn r2464<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::ShowStmt(P::new(ShowStmt {
        tp: ShowStmtType::ImportGroups,
        show_group_key: p.ident(b + 2)?,
        ..Default::default()
    })))
}

/// `ShowTargetFilterable: ShowImportJobsTarget`
#[inline(always)]
fn r2465<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::ShowStmt(P::new(ShowStmt {
        tp: ShowStmtType::ImportJobs,
        raw_import_job: *p.peek::<bool>(b)?,
        ..Default::default()
    })))
}

/// `ShowTargetFilterable: distribution jobs`
#[inline(always)]
fn r2466<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::ShowStmt(P::new(ShowStmt {
        tp: ShowStmtType::DistributionJobs,
        ..Default::default()
    })))
}

/// `ShowLikeOrWhereOpt: like SimpleExpr`
#[inline(always)]
fn r2468<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::PatternLikeOrIlikeExpr(P::new(
        PatternLikeOrIlikeExpr {
            pattern: p.get::<Expr>(b + 1)?,
            escape: b'\\',
            escape_explicit: false,
            is_like: true,
            expr: Default::default(),
            not: Default::default(),
            pos: 0,
        },
    )))
}

/// `StatementScope: `
#[inline(always)]
fn r2478<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::StatementScope(StatementScope::Session))
}

/// `StatementScope: global`
#[inline(always)]
fn r2479<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::StatementScope(StatementScope::Global))
}

/// `StatementScope: instance`
#[inline(always)]
fn r2480<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::StatementScope(StatementScope::Instance))
}

/// `ShowTableAliasOpt: FromOrIn TableName`
#[inline(always)]
fn r2486<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::TableName(p.get::<P<TableName>>(b + 1)?))
}

/// `FlushStmt: flush NoWriteToBinLogAliasOpt FlushOption`
#[inline(always)]
fn r2489<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut tmp = p.get::<P<FlushStmt>>(b + 2)?;
    tmp.no_write_to_bin_log = *p.peek::<bool>(b + 1)?;
    Ok(Val::Stmt(Stmt::from(tmp)))
}

/// `FlushOption: privileges`
#[inline(always)]
fn r2492<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::FlushStmt(P::new(FlushStmt {
        tp: FlushStmtType::Privileges,
        ..Default::default()
    })))
}

/// `FlushOption: status`
#[inline(always)]
fn r2493<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::FlushStmt(P::new(FlushStmt {
        tp: FlushStmtType::Status,
        ..Default::default()
    })))
}

/// `FlushOption: tidb plugins PluginNameList`
#[inline(always)]
fn r2494<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::FlushStmt(P::new(FlushStmt {
        tp: FlushStmtType::TiDBPlugin,
        plugins: p.get::<Vec<Str>>(b + 2)?,
        ..Default::default()
    })))
}

/// `FlushOption: hosts`
#[inline(always)]
fn r2495<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::FlushStmt(P::new(FlushStmt {
        tp: FlushStmtType::Hosts,
        ..Default::default()
    })))
}

/// `FlushOption: LogTypeOpt logs`
#[inline(always)]
fn r2496<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::FlushStmt(P::new(FlushStmt {
        tp: FlushStmtType::Logs,
        log_type: *p.peek::<LogType>(b)?,
        ..Default::default()
    })))
}

/// `FlushOption: TableOrTables TableNameListOpt WithReadLockOpt`
#[inline(always)]
fn r2497<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::FlushStmt(P::new(FlushStmt {
        tp: FlushStmtType::Tables,
        tables: p.get::<Vec<TableName>>(b + 1)?,
        read_lock: *p.peek::<bool>(b + 2)?,
        ..Default::default()
    })))
}

/// `FlushOption: clientErrorsSummary`
#[inline(always)]
fn r2498<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::FlushStmt(P::new(FlushStmt {
        tp: FlushStmtType::ClientErrorsSummary,
        ..Default::default()
    })))
}

/// `FlushOption: statsDelta StatsObjectList ClusterOpt`
#[inline(always)]
fn r2499<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::FlushStmt(P::new(FlushStmt {
        tp: FlushStmtType::StatsDelta,
        flush_objects: p.get::<Vec<StatsObject>>(b + 1)?,
        is_cluster: *p.peek::<bool>(b + 2)?,
        ..Default::default()
    })))
}

/// `LogTypeOpt: `
#[inline(always)]
fn r2500<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::LogType(LogType::Default))
}

/// `LogTypeOpt: binaryType`
#[inline(always)]
fn r2501<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::LogType(LogType::Binary))
}

/// `LogTypeOpt: engine`
#[inline(always)]
fn r2502<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::LogType(LogType::Engine))
}

/// `LogTypeOpt: errorKwd`
#[inline(always)]
fn r2503<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::LogType(LogType::Error))
}

/// `LogTypeOpt: general`
#[inline(always)]
fn r2504<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::LogType(LogType::General))
}

/// `LogTypeOpt: slow`
#[inline(always)]
fn r2505<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::LogType(LogType::Slow))
}

/// `StatementList: Statement`
#[inline(always)]
fn r2655<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(p.get_opt(b)?.map_or(Val::None, Val::Done))
}

/// `StatementList: StatementList ';' Statement`
#[inline(always)]
fn r2656<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(p.get_opt(b + 2)?.map_or(Val::None, Val::Done))
}

/// `Constraint: ConstraintKeywordOpt ConstraintElem`
#[inline(always)]
fn r2657<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut cst = p.get::<P<Constraint>>(b + 1)?;
    if !p.is_nil(b) {
        cst.name = p.get::<Str>(b)?;
        cst.is_empty_index = cst.name.len() == 0;
    }
    Ok(Val::Constraint(cst))
}

/// `ConstraintVectorIndex: vectorType index IfNotExists IndexNameAndTypeOpt '(' IndexPartSpecificationList ')' IndexOptionList`
#[inline(always)]
fn r2658<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut c = P::new(Constraint {
        if_not_exists: *p.peek::<bool>(b + 2)?,
        tp: ConstraintType::Vector,
        keys: p.get::<Vec<IndexPartSpecification>>(b + 5)?,
        name: nn!(P::<NullString>::peek(nn!(item(
            &p.peek::<Vec<Val>>(b + 3)?,
            0
        ))))
        .string
        .clone(),
        is_empty_index: nn!(P::<NullString>::peek(nn!(item(
            &p.peek::<Vec<Val>>(b + 3)?,
            0
        ))))
        .empty,
        ..Default::default()
    });
    if !p.is_nil(b + 7) {
        c.option = Some(p.get::<P<IndexOption>>(b + 7)?);
    } else {
        c.option = Some(P::new(IndexOption::default()));
    }
    {
        let mut index_type = nn!(item(&p.peek::<Vec<Val>>(b + 3)?, 1)).clone();
        if !matches!(index_type, Val::None) {
            nn!(c.option.as_mut()).tp = *nn!(IndexType::peek(&index_type));
        }
    }
    Ok(Val::Constraint(c))
}

/// `ConstraintColumnarIndex: columnar index IfNotExists IndexNameAndTypeOpt '(' IndexPartSpecificationList ')' IndexOptionList`
#[inline(always)]
fn r2659<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut c = P::new(Constraint {
        if_not_exists: *p.peek::<bool>(b + 2)?,
        tp: ConstraintType::Columnar,
        keys: p.get::<Vec<IndexPartSpecification>>(b + 5)?,
        name: nn!(P::<NullString>::peek(nn!(item(
            &p.peek::<Vec<Val>>(b + 3)?,
            0
        ))))
        .string
        .clone(),
        is_empty_index: nn!(P::<NullString>::peek(nn!(item(
            &p.peek::<Vec<Val>>(b + 3)?,
            0
        ))))
        .empty,
        ..Default::default()
    });
    if !p.is_nil(b + 7) {
        c.option = Some(p.get::<P<IndexOption>>(b + 7)?);
    } else {
        c.option = Some(P::new(IndexOption::default()));
    }
    {
        let mut index_type = nn!(item(&p.peek::<Vec<Val>>(b + 3)?, 1)).clone();
        if !matches!(index_type, Val::None) {
            nn!(c.option.as_mut()).tp = *nn!(IndexType::peek(&index_type));
        }
    }
    Ok(Val::Constraint(c))
}

/// `ConstraintWithColumnarIndex: ConstraintColumnarIndex`
#[inline(always)]
fn r2662<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Constraint(p.get::<P<Constraint>>(b)?))
}

/// `TableElementList: TableElement`
#[inline(always)]
fn r2667<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut yy = Val::None;
    if !p.is_nil(b) {
        yy = Val::Any(vec![p.get::<Val>(b)?]);
    } else {
        yy = Val::Any(Vec::new());
    }
    Ok(yy)
}

/// `TableElementList: TableElementList ',' TableElement`
#[inline(always)]
fn r2668<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut yy = Val::None;
    if !p.is_nil(b + 2) {
        yy = Val::Any(pushed(p.get::<Vec<Val>>(b)?, p.take(b + 2)));
    } else {
        yy = p.take(b);
    }
    Ok(yy)
}

/// `TableElementListOpt: `
#[inline(always)]
fn r2669<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut column_defs: Vec<ColumnDef> = Default::default();
    let mut constraints: Vec<Constraint> = Default::default();
    Ok(Val::CreateTableStmt(P::new(CreateTableStmt {
        cols: column_defs,
        constraints: constraints,
        ..Default::default()
    })))
}

/// `TableElementListOpt: '(' TableElementList ')'`
#[inline(always)]
fn r2670<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut tes = p.get::<Vec<Val>>(b + 1)?;
    let mut column_defs: Vec<ColumnDef> = Default::default();
    let mut constraints: Vec<Constraint> = Default::default();
    for mut te in tes {
        match te {
            Val::ColumnDef(mut te) => {
                column_defs.push(te.into_inner());
            }
            Val::Constraint(mut te) => {
                constraints.push(te.into_inner());
            }
            _ => {}
        }
    }
    Ok(Val::CreateTableStmt(P::new(CreateTableStmt {
        cols: column_defs,
        constraints: constraints,
        ..Default::default()
    })))
}

/// `TableOption: storageClass EqOpt StringName`
#[inline(always)]
fn r2672<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::TableOption(P::new(TableOption {
        tp: TableOptionType::StorageClass,
        str_value: to_upper(p.ident_ref(b + 2)?),
        ..Default::default()
    })))
}

/// `TableOption: DefaultKwdOpt CharsetKw EqOpt CharsetName`
#[inline(always)]
fn r2673<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::TableOption(P::new(TableOption {
        tp: TableOptionType::Charset,
        str_value: p.ident(b + 3)?,
        uint_value: 0,
        ..Default::default()
    })))
}

/// `TableOption: DefaultKwdOpt collate EqOpt CollationName`
#[inline(always)]
fn r2674<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::TableOption(P::new(TableOption {
        tp: TableOptionType::Collate,
        str_value: p.ident(b + 3)?,
        uint_value: 0,
        ..Default::default()
    })))
}

/// `TableOption: ForceOpt autoIncrement EqOpt LengthNum`
#[inline(always)]
fn r2675<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::TableOption(P::new(TableOption {
        tp: TableOptionType::AutoIncrement,
        uint_value: *p.peek::<u64>(b + 3)?,
        bool_value: *p.peek::<bool>(b)?,
        ..Default::default()
    })))
}

/// `TableOption: autoIdCache EqOpt LengthNum`
#[inline(always)]
fn r2676<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::TableOption(P::new(TableOption {
        tp: TableOptionType::AutoIdCache,
        uint_value: *p.peek::<u64>(b + 2)?,
        ..Default::default()
    })))
}

/// `TableOption: ForceOpt autoRandomBase EqOpt LengthNum`
#[inline(always)]
fn r2677<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::TableOption(P::new(TableOption {
        tp: TableOptionType::AutoRandomBase,
        uint_value: *p.peek::<u64>(b + 3)?,
        bool_value: *p.peek::<bool>(b)?,
        ..Default::default()
    })))
}

/// `TableOption: avgRowLength EqOpt LengthNum`
#[inline(always)]
fn r2678<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::TableOption(P::new(TableOption {
        tp: TableOptionType::AvgRowLength,
        uint_value: *p.peek::<u64>(b + 2)?,
        ..Default::default()
    })))
}

/// `TableOption: connection EqOpt stringLit`
#[inline(always)]
fn r2679<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::TableOption(P::new(TableOption {
        tp: TableOptionType::Connection,
        str_value: p.ident(b + 2)?,
        ..Default::default()
    })))
}

/// `TableOption: checksum EqOpt LengthNum`
#[inline(always)]
fn r2680<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::TableOption(P::new(TableOption {
        tp: TableOptionType::CheckSum,
        uint_value: *p.peek::<u64>(b + 2)?,
        ..Default::default()
    })))
}

/// `TableOption: tableChecksum EqOpt LengthNum`
#[inline(always)]
fn r2681<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::TableOption(P::new(TableOption {
        tp: TableOptionType::TableCheckSum,
        uint_value: *p.peek::<u64>(b + 2)?,
        ..Default::default()
    })))
}

/// `TableOption: password EqOpt stringLit`
#[inline(always)]
fn r2682<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut yy = Val::None;
    yy = Val::TableOption(P::new(TableOption {
        tp: TableOptionType::Password,
        str_value: p.ident(b + 2)?,
        ..Default::default()
    }));
    let e = p.errorf(
        "The PASSWORD option is parsed but ignored by all storage engines.",
        &[],
    );
    p.append_error(e);
    p.last_error_as_warn();
    Ok(yy)
}

/// `TableOption: compression EqOpt stringLit`
#[inline(always)]
fn r2683<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::TableOption(P::new(TableOption {
        tp: TableOptionType::Compression,
        str_value: p.ident(b + 2)?,
        ..Default::default()
    })))
}

/// `TableOption: keyBlockSize EqOpt LengthNum`
#[inline(always)]
fn r2684<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::TableOption(P::new(TableOption {
        tp: TableOptionType::KeyBlockSize,
        uint_value: *p.peek::<u64>(b + 2)?,
        ..Default::default()
    })))
}

/// `TableOption: delayKeyWrite EqOpt LengthNum`
#[inline(always)]
fn r2685<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::TableOption(P::new(TableOption {
        tp: TableOptionType::DelayKeyWrite,
        uint_value: *p.peek::<u64>(b + 2)?,
        ..Default::default()
    })))
}

/// `TableOption: RowFormat`
#[inline(always)]
fn r2686<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::TableOption(P::new(TableOption {
        tp: TableOptionType::RowFormat,
        uint_value: *p.peek::<u64>(b)?,
        ..Default::default()
    })))
}

/// `TableOption: statsPersistent EqOpt StatsPersistentVal`
#[inline(always)]
fn r2687<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::TableOption(P::new(TableOption {
        tp: TableOptionType::StatsPersistent,
        ..Default::default()
    })))
}

/// `TableOption: statsAutoRecalc EqOpt LengthNum`
#[inline(always)]
fn r2688<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut yy = Val::None;
    let mut n = *p.peek::<u64>(b + 2)?;
    if n != 0 && n != 1 {
        let e = p.errorf(
            "The value of STATS_AUTO_RECALC must be one of [0|1|DEFAULT].",
            &[],
        );
        p.append_error(e);
        return Err(Abort);
    }
    yy = Val::TableOption(P::new(TableOption {
        tp: TableOptionType::StatsAutoRecalc,
        uint_value: n,
        ..Default::default()
    }));
    let e = p.errorf(
        "The STATS_AUTO_RECALC is parsed but ignored by all storage engines.",
        &[],
    );
    p.append_error(e);
    p.last_error_as_warn();
    Ok(yy)
}

/// `TableOption: statsAutoRecalc EqOpt defaultKwd`
#[inline(always)]
fn r2689<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut yy = Val::None;
    yy = Val::TableOption(P::new(TableOption {
        tp: TableOptionType::StatsAutoRecalc,
        default: true,
        ..Default::default()
    }));
    let e = p.errorf(
        "The STATS_AUTO_RECALC is parsed but ignored by all storage engines.",
        &[],
    );
    p.append_error(e);
    p.last_error_as_warn();
    Ok(yy)
}

/// `TableOption: statsSamplePages EqOpt LengthNum`
#[inline(always)]
fn r2690<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut yy = Val::None;
    yy = Val::TableOption(P::new(TableOption {
        tp: TableOptionType::StatsSamplePages,
        uint_value: *p.peek::<u64>(b + 2)?,
        ..Default::default()
    }));
    let e = p.errorf(
        "The STATS_SAMPLE_PAGES is parsed but ignored by all storage engines.",
        &[],
    );
    p.append_error(e);
    p.last_error_as_warn();
    Ok(yy)
}

/// `TableOption: statsSamplePages EqOpt defaultKwd`
#[inline(always)]
fn r2691<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut yy = Val::None;
    yy = Val::TableOption(P::new(TableOption {
        tp: TableOptionType::StatsSamplePages,
        default: true,
        ..Default::default()
    }));
    let e = p.errorf(
        "The STATS_SAMPLE_PAGES is parsed but ignored by all storage engines.",
        &[],
    );
    p.append_error(e);
    p.last_error_as_warn();
    Ok(yy)
}

/// `TableOption: statsBuckets EqOpt LengthNum`
#[inline(always)]
fn r2692<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::TableOption(P::new(TableOption {
        tp: TableOptionType::StatsBuckets,
        uint_value: *p.peek::<u64>(b + 2)?,
        ..Default::default()
    })))
}

/// `TableOption: statsTopN EqOpt LengthNum`
#[inline(always)]
fn r2693<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::TableOption(P::new(TableOption {
        tp: TableOptionType::StatsTopN,
        uint_value: *p.peek::<u64>(b + 2)?,
        ..Default::default()
    })))
}

/// `TableOption: statsSampleRate EqOpt NumLiteral`
#[inline(always)]
fn r2694<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut yy = Val::None;
    yy = Val::TableOption(P::new(TableOption {
        tp: TableOptionType::StatsSampleRate,
        value: Some({
            let v = p.take(b + 2);
            value_expr_with(v, "", "")?
        }),
        ..Default::default()
    }));
    Ok(yy)
}

/// `TableOption: statsColChoice EqOpt stringLit`
#[inline(always)]
fn r2695<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::TableOption(P::new(TableOption {
        tp: TableOptionType::StatsColsChoice,
        str_value: p.ident(b + 2)?,
        ..Default::default()
    })))
}

/// `TableOption: statsColList EqOpt stringLit`
#[inline(always)]
fn r2696<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::TableOption(P::new(TableOption {
        tp: TableOptionType::StatsColList,
        str_value: p.ident(b + 2)?,
        ..Default::default()
    })))
}

/// `TableOption: shardRowIDBits EqOpt LengthNum`
#[inline(always)]
fn r2697<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::TableOption(P::new(TableOption {
        tp: TableOptionType::ShardRowID,
        uint_value: *p.peek::<u64>(b + 2)?,
        ..Default::default()
    })))
}

/// `TableOption: preSplitRegions EqOpt LengthNum`
#[inline(always)]
fn r2698<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::TableOption(P::new(TableOption {
        tp: TableOptionType::PreSplitRegion,
        uint_value: *p.peek::<u64>(b + 2)?,
        ..Default::default()
    })))
}

/// `TableOption: packKeys EqOpt StatsPersistentVal`
#[inline(always)]
fn r2699<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::TableOption(P::new(TableOption {
        tp: TableOptionType::PackKeys,
        ..Default::default()
    })))
}

/// `TableOption: storage memory`
#[inline(always)]
fn r2700<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut yy = Val::None;
    yy = Val::TableOption(P::new(TableOption {
        tp: TableOptionType::StorageMedia,
        str_value: Str::from_static("MEMORY"),
        ..Default::default()
    }));
    let e = p.errorf(
        "The STORAGE clause is parsed but ignored by all storage engines.",
        &[],
    );
    p.append_error(e);
    p.last_error_as_warn();
    Ok(yy)
}

/// `TableOption: storage disk`
#[inline(always)]
fn r2701<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut yy = Val::None;
    yy = Val::TableOption(P::new(TableOption {
        tp: TableOptionType::StorageMedia,
        str_value: Str::from_static("DISK"),
        ..Default::default()
    }));
    let e = p.errorf(
        "The STORAGE clause is parsed but ignored by all storage engines.",
        &[],
    );
    p.append_error(e);
    p.last_error_as_warn();
    Ok(yy)
}

/// `TableOption: secondaryEngine EqOpt null`
#[inline(always)]
fn r2702<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut yy = Val::None;
    yy = Val::TableOption(P::new(TableOption {
        tp: TableOptionType::SecondaryEngineNull,
        ..Default::default()
    }));
    let e = p.errorf(
        "The SECONDARY_ENGINE clause is parsed but ignored by all storage engines.",
        &[],
    );
    p.append_error(e);
    p.last_error_as_warn();
    Ok(yy)
}

/// `TableOption: secondaryEngine EqOpt StringName`
#[inline(always)]
fn r2703<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut yy = Val::None;
    yy = Val::TableOption(P::new(TableOption {
        tp: TableOptionType::SecondaryEngine,
        str_value: p.ident(b + 2)?,
        ..Default::default()
    }));
    let e = p.errorf(
        "The SECONDARY_ENGINE clause is parsed but ignored by all storage engines.",
        &[],
    );
    p.append_error(e);
    p.last_error_as_warn();
    Ok(yy)
}

/// `TableOption: union EqOpt '(' TableNameListOpt ')'`
#[inline(always)]
fn r2704<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut yy = Val::None;
    yy = Val::TableOption(P::new(TableOption {
        tp: TableOptionType::Union,
        table_names: p.get::<Vec<TableName>>(b + 3)?,
        ..Default::default()
    }));
    let e = p.errorf(
        "The UNION option is parsed but ignored by all storage engines.",
        &[],
    );
    p.append_error(e);
    p.last_error_as_warn();
    Ok(yy)
}

/// `TableOption: encryption EqOpt EncryptionOpt`
#[inline(always)]
fn r2705<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut yy = Val::None;
    yy = Val::TableOption(P::new(TableOption {
        tp: TableOptionType::Encryption,
        str_value: p.ident(b + 2)?,
        ..Default::default()
    }));
    let e = p.errorf(
        "The ENCRYPTION option is parsed but ignored by all storage engines.",
        &[],
    );
    p.append_error(e);
    p.last_error_as_warn();
    Ok(yy)
}

/// `TableOption: ttl EqOpt Identifier '+' interval Literal TimeUnit`
#[inline(always)]
fn r2706<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut yy = Val::None;
    yy = Val::TableOption(P::new(TableOption {
        tp: TableOptionType::TTL,
        column_name: Some(P::new(ColumnName {
            name: p.ci(b + 2)?,
            ..Default::default()
        })),
        value: Some({
            let v = Val::Expr(p.get::<Expr>(b + 5)?);
            p.value_expr(v)?
        }),
        time_unit_value: Some(P::new(TimeUnitExpr {
            unit: *p.peek::<TimeUnitType>(b + 6)?,
            ..Default::default()
        })),
        ..Default::default()
    }));
    Ok(yy)
}

/// `TableOption: ttlEnable EqOpt stringLit`
#[inline(always)]
fn r2707<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut yy = Val::None;
    let mut on_or_off = to_lower(p.ident_ref(b + 2)?);
    if same(&on_or_off, "on") {
        yy = Val::TableOption(P::new(TableOption {
            tp: TableOptionType::TTLEnable,
            bool_value: true,
            ..Default::default()
        }));
    } else if same(&on_or_off, "off") {
        yy = Val::TableOption(P::new(TableOption {
            tp: TableOptionType::TTLEnable,
            bool_value: false,
            ..Default::default()
        }));
    } else {
        let e = p.errorf("The TTL_ENABLE option has to be set 'ON' or 'OFF'", &[]);
        p.append_error(e);
        return Err(Abort);
    }
    Ok(yy)
}

/// `TableOption: ttlJobInterval EqOpt stringLit`
#[inline(always)]
fn r2708<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let _ = match parse_duration(p.ident_ref(b + 2)?) {
        Ok(v) => v,
        Err(err) => {
            let e = p.errorf(
                "The TTL_JOB_INTERVAL option is not a valid duration: %s",
                &[Arg::S(bytes(&err.full()))],
            );
            p.append_error(e);
            return Err(Abort);
        }
    };
    Ok(Val::TableOption(P::new(TableOption {
        tp: TableOptionType::TTLJobInterval,
        str_value: p.ident(b + 2)?,
        ..Default::default()
    })))
}

/// `TableOption: autoextendSize EqOpt StringName`
#[inline(always)]
fn r2709<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut yy = Val::None;
    yy = Val::TableOption(P::new(TableOption {
        tp: TableOptionType::AutoextendSize,
        str_value: p.ident(b + 2)?,
        ..Default::default()
    }));
    let e = p.errorf(
        "The AUTOEXTEND_SIZE option is parsed but ignored by all storage engines.",
        &[],
    );
    p.append_error(e);
    p.last_error_as_warn();
    Ok(yy)
}

/// `TableOption: affinity EqOpt StringName`
#[inline(always)]
fn r2710<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::TableOption(P::new(TableOption {
        tp: TableOptionType::Affinity,
        str_value: p.ident(b + 2)?,
        ..Default::default()
    })))
}

/// `TableOption: affinity tableKwd group EqOpt StringName`
#[inline(always)]
fn r2711<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::TableOption(P::new(TableOption {
        tp: TableOptionType::AffinityTableGroup,
        str_value: p.ident(b + 4)?,
        ..Default::default()
    })))
}

/// `TableOption: pageChecksum EqOpt LengthNum`
#[inline(always)]
fn r2712<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut yy = Val::None;
    yy = Val::TableOption(P::new(TableOption {
        tp: TableOptionType::PageChecksum,
        uint_value: *p.peek::<u64>(b + 2)?,
        ..Default::default()
    }));
    let e = p.errorf(
        "The PAGE_CHECKSUM option is parsed but ignored by all storage engines.",
        &[],
    );
    p.append_error(e);
    p.last_error_as_warn();
    Ok(yy)
}

/// `TableOption: pageCompressed EqOpt LengthNum`
#[inline(always)]
fn r2713<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut yy = Val::None;
    yy = Val::TableOption(P::new(TableOption {
        tp: TableOptionType::PageCompressed,
        uint_value: *p.peek::<u64>(b + 2)?,
        ..Default::default()
    }));
    let e = p.errorf(
        "The PAGE_COMPRESSED option is parsed but ignored by all storage engines.",
        &[],
    );
    p.append_error(e);
    p.last_error_as_warn();
    Ok(yy)
}

/// `TableOption: pageCompressionLevel EqOpt LengthNum`
#[inline(always)]
fn r2714<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut yy = Val::None;
    yy = Val::TableOption(P::new(TableOption {
        tp: TableOptionType::PageCompressionLevel,
        uint_value: *p.peek::<u64>(b + 2)?,
        ..Default::default()
    }));
    let e = p.errorf(
        "The PAGE_COMPRESSION_LEVEL option is parsed but ignored by all storage engines.",
        &[],
    );
    p.append_error(e);
    p.last_error_as_warn();
    Ok(yy)
}

/// `TableOption: transactional EqOpt LengthNum`
#[inline(always)]
fn r2715<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut yy = Val::None;
    yy = Val::TableOption(P::new(TableOption {
        tp: TableOptionType::Transactional,
        uint_value: *p.peek::<u64>(b + 2)?,
        ..Default::default()
    }));
    let e = p.errorf(
        "The TRANSACTIONAL option is parsed but ignored by all storage engines.",
        &[],
    );
    p.append_error(e);
    p.last_error_as_warn();
    Ok(yy)
}

/// `TableOption: sequence EqOpt LengthNum`
#[inline(always)]
fn r2716<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut yy = Val::None;
    yy = Val::TableOption(P::new(TableOption {
        tp: TableOptionType::Sequence,
        uint_value: *p.peek::<u64>(b + 2)?,
        ..Default::default()
    }));
    let e = p.errorf("The SEQUENCE option is parsed but ignored by all storage engines. Use CREATE SEQUENCE instead.", &[]);
    p.append_error(e);
    p.last_error_as_warn();
    Ok(yy)
}

/// `TableOption: ietfQuotes EqOpt StringName`
#[inline(always)]
fn r2717<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut yy = Val::None;
    yy = Val::TableOption(P::new(TableOption {
        tp: TableOptionType::IetfQuotes,
        str_value: p.ident(b + 2)?,
        ..Default::default()
    }));
    let e = p.errorf(
        "The IETF_QUOTES option is parsed but ignored by all storage engines.",
        &[],
    );
    p.append_error(e);
    p.last_error_as_warn();
    Ok(yy)
}

/// `CreateTableOptionList: CreateTableOption`
#[inline(always)]
fn r2724<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::TableOptionList(vec![
        p.get::<P<TableOption>>(b)?.into_inner(),
    ]))
}

/// `CreateTableOptionList: CreateTableOptionList CreateTableOption`
#[inline(always)]
fn r2725<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::TableOptionList(pushed(
        p.get::<Vec<TableOption>>(b)?,
        p.get::<P<TableOption>>(b + 1)?.into_inner(),
    )))
}

/// `CreateTableOptionList: CreateTableOptionList ',' CreateTableOption`
#[inline(always)]
fn r2726<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::TableOptionList(pushed(
        p.get::<Vec<TableOption>>(b)?,
        p.get::<P<TableOption>>(b + 2)?.into_inner(),
    )))
}

/// `CreateTableOption: start transaction`
#[inline(always)]
fn r2728<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    if !p.options.enable_unsupported_mysql_syntax {
        let e = errs::ERR_SYNTAX.plain();
        p.append_error(e);
        return Err(Abort);
    }
    Ok(Val::TableOption(P::new(TableOption {
        tp: TableOptionType::StartTransaction,
        ..Default::default()
    })))
}

/// `TruncateTableStmt: truncate OptTable TableName`
#[inline(always)]
fn r2736<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(TruncateTableStmt {
        table: p.get::<P<TableName>>(b + 2)?,
        text: Text::default(),
    }))))
}

/// `RowFormat: rowFormat EqOpt dynamic`
#[inline(always)]
fn r2738<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Uint64(2))
}

/// `RowFormat: rowFormat EqOpt fixed`
#[inline(always)]
fn r2739<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Uint64(3))
}

/// `RowFormat: rowFormat EqOpt compressed`
#[inline(always)]
fn r2740<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Uint64(4))
}

/// `RowFormat: rowFormat EqOpt redundant`
#[inline(always)]
fn r2741<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Uint64(5))
}

/// `RowFormat: rowFormat EqOpt compact`
#[inline(always)]
fn r2742<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Uint64(6))
}

/// `RowFormat: rowFormat EqOpt tokudbDefault`
#[inline(always)]
fn r2743<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Uint64(7))
}

/// `RowFormat: rowFormat EqOpt tokudbSmall`
#[inline(always)]
fn r2745<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Uint64(9))
}

/// `RowFormat: rowFormat EqOpt tokudbZlib`
#[inline(always)]
fn r2746<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Uint64(10))
}

/// `RowFormat: rowFormat EqOpt tokudbZstd`
#[inline(always)]
fn r2747<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Uint64(15))
}

/// `RowFormat: rowFormat EqOpt tokudbQuickLZ`
#[inline(always)]
fn r2748<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Uint64(11))
}

/// `RowFormat: rowFormat EqOpt tokudbLzma`
#[inline(always)]
fn r2749<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Uint64(12))
}

/// `RowFormat: rowFormat EqOpt tokudbSnappy`
#[inline(always)]
fn r2750<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Uint64(13))
}

/// `RowFormat: rowFormat EqOpt tokudbUncompressed`
#[inline(always)]
fn r2751<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Uint64(14))
}

/// `NumericType: IntegerType OptFieldLen FieldOpts`
#[inline(always)]
fn r2755<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut tp = P::new(FieldType::new(*p.peek::<u8>(b)?));
    tp.set_flen(*p.peek::<i64>(b + 1)?);
    for mut o in p.get::<Vec<TypeOpt>>(b + 2)? {
        if o.is_unsigned {
            tp.add_flag(mysql::UNSIGNED_FLAG);
        }
        if o.is_zerofill {
            tp.add_flag(mysql::ZEROFILL_FLAG);
        }
    }
    Ok(Val::FieldType(tp))
}

/// `NumericType: BooleanType FieldOpts`
#[inline(always)]
fn r2756<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut tp = P::new(FieldType::new(*p.peek::<u8>(b)?));
    tp.set_flen(1);
    for mut o in p.get::<Vec<TypeOpt>>(b + 1)? {
        if o.is_unsigned {
            tp.add_flag(mysql::UNSIGNED_FLAG);
        }
        if o.is_zerofill {
            tp.add_flag(mysql::ZEROFILL_FLAG);
        }
    }
    Ok(Val::FieldType(tp))
}

/// `NumericType: FixedPointType FloatOpt FieldOpts`
#[inline(always)]
fn r2757<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut fopt = p.get::<P<FloatOpt>>(b + 1)?;
    let mut tp = P::new(FieldType::new(*p.peek::<u8>(b)?));
    tp.set_flen(fopt.flen);
    tp.set_decimal(fopt.decimal);
    for mut o in p.get::<Vec<TypeOpt>>(b + 2)? {
        if o.is_unsigned {
            tp.add_flag(mysql::UNSIGNED_FLAG);
        }
        if o.is_zerofill {
            tp.add_flag(mysql::ZEROFILL_FLAG);
        }
    }
    Ok(Val::FieldType(tp))
}

/// `NumericType: FloatingPointType FloatOpt FieldOpts`
#[inline(always)]
fn r2758<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut fopt = p.get::<P<FloatOpt>>(b + 1)?;
    let mut tp = P::new(FieldType::new(*p.peek::<u8>(b)?));
    if tp.get_type() == mysql::TYPE_DOUBLE && p.options.strict_double_field_type {
        if fopt.flen != -1 && fopt.decimal == -1 {
            let e = errs::ERR_SYNTAX.plain();
            p.append_error(e);
            return Err(Abort);
        }
    }
    tp.set_flen(fopt.flen);
    if tp.get_type() == mysql::TYPE_FLOAT && fopt.decimal == -1 && tp.get_flen() <= 53 {
        if tp.get_flen() > 24 {
            tp.set_type(mysql::TYPE_DOUBLE);
        }
        tp.set_flen(-1);
    }
    tp.set_decimal(fopt.decimal);
    for mut o in p.get::<Vec<TypeOpt>>(b + 2)? {
        if o.is_unsigned {
            tp.add_flag(mysql::UNSIGNED_FLAG);
        }
        if o.is_zerofill {
            tp.add_flag(mysql::ZEROFILL_FLAG);
        }
    }
    Ok(Val::FieldType(tp))
}

/// `NumericType: BitValueType OptFieldLen`
#[inline(always)]
fn r2759<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut tp = P::new(FieldType::new(*p.peek::<u8>(b)?));
    tp.set_flen(*p.peek::<i64>(b + 1)?);
    if tp.get_flen() == -1 {
        tp.set_flen(1);
    }
    Ok(Val::FieldType(tp))
}

/// `IntegerType: tinyIntType`
#[inline(always)]
fn r2760<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Byte(mysql::TYPE_TINY))
}

/// `IntegerType: smallIntType`
#[inline(always)]
fn r2761<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Byte(mysql::TYPE_SHORT))
}

/// `IntegerType: mediumIntType`
#[inline(always)]
fn r2762<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Byte(mysql::TYPE_INT24))
}

/// `IntegerType: intType`
#[inline(always)]
fn r2764<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Byte(mysql::TYPE_LONG))
}

/// `IntegerType: int8Type`
#[inline(always)]
fn r2769<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Byte(mysql::TYPE_LONGLONG))
}

/// `FixedPointType: decimalType`
#[inline(always)]
fn r2777<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Byte(mysql::TYPE_NEW_DECIMAL))
}

/// `FloatingPointType: floatType`
#[inline(always)]
fn r2780<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Byte(mysql::TYPE_FLOAT))
}

/// `FloatingPointType: realType`
#[inline(always)]
fn r2781<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut yy = Val::None;
    if p.sql_mode().has_real_as_float_mode() {
        yy = Val::Byte(mysql::TYPE_FLOAT);
    } else {
        yy = Val::Byte(mysql::TYPE_DOUBLE);
    }
    Ok(yy)
}

/// `FloatingPointType: doubleType`
#[inline(always)]
fn r2782<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Byte(mysql::TYPE_DOUBLE))
}

/// `BitValueType: bitType`
#[inline(always)]
fn r2786<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Byte(mysql::TYPE_BIT))
}

/// `StringType: Char FieldLen OptBinary`
#[inline(always)]
fn r2787<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut tp = P::new(FieldType::new(mysql::TYPE_STRING));
    tp.set_flen(*p.peek::<i64>(b + 1)?);
    tp.set_charset(&p.peek::<P<OptBinary>>(b + 2)?.charset);
    if p.peek::<P<OptBinary>>(b + 2)?.is_binary {
        tp.add_flag(mysql::BINARY_FLAG);
    }
    Ok(Val::FieldType(tp))
}

/// `StringType: Char OptBinary`
#[inline(always)]
fn r2788<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut tp = P::new(FieldType::new(mysql::TYPE_STRING));
    tp.set_charset(&p.peek::<P<OptBinary>>(b + 1)?.charset);
    if p.peek::<P<OptBinary>>(b + 1)?.is_binary {
        tp.add_flag(mysql::BINARY_FLAG);
    }
    Ok(Val::FieldType(tp))
}

/// `StringType: Varchar FieldLen OptBinary`
#[inline(always)]
fn r2791<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut tp = P::new(FieldType::new(mysql::TYPE_VARCHAR));
    tp.set_flen(*p.peek::<i64>(b + 1)?);
    tp.set_charset(&p.peek::<P<OptBinary>>(b + 2)?.charset);
    if p.peek::<P<OptBinary>>(b + 2)?.is_binary {
        tp.add_flag(mysql::BINARY_FLAG);
    }
    Ok(Val::FieldType(tp))
}

/// `StringType: binaryType OptFieldLen`
#[inline(always)]
fn r2793<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut tp = P::new(FieldType::new(mysql::TYPE_STRING));
    tp.set_flen(*p.peek::<i64>(b + 1)?);
    tp.set_charset("binary");
    tp.set_collate("binary");
    tp.add_flag(mysql::BINARY_FLAG);
    Ok(Val::FieldType(tp))
}

/// `StringType: varbinaryType FieldLen`
#[inline(always)]
fn r2794<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut tp = P::new(FieldType::new(mysql::TYPE_VARCHAR));
    tp.set_flen(*p.peek::<i64>(b + 1)?);
    tp.set_charset("binary");
    tp.set_collate("binary");
    tp.add_flag(mysql::BINARY_FLAG);
    Ok(Val::FieldType(tp))
}

/// `StringType: BlobType`
#[inline(always)]
fn r2795<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut tp = p.get::<P<FieldType>>(b)?;
    tp.set_charset("binary");
    tp.set_collate("binary");
    tp.add_flag(mysql::BINARY_FLAG);
    Ok(Val::FieldType(tp))
}

/// `StringType: TextType OptCharsetWithOptBinary`
#[inline(always)]
fn r2796<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut tp = p.get::<P<FieldType>>(b)?;
    tp.set_charset(&p.peek::<P<OptBinary>>(b + 1)?.charset);
    if same(&p.peek::<P<OptBinary>>(b + 1)?.charset, "binary") {
        tp.add_flag(mysql::BINARY_FLAG);
        tp.set_collate("binary");
    }
    if p.peek::<P<OptBinary>>(b + 1)?.is_binary {
        tp.add_flag(mysql::BINARY_FLAG);
    }
    Ok(Val::FieldType(tp))
}

/// `StringType: enum '(' TextStringList ')' OptCharsetWithOptBinary`
#[inline(always)]
fn r2797<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    elements(p, b, FieldType::new(mysql::TYPE_ENUM))
}

/// `StringType: set '(' TextStringList ')' OptCharsetWithOptBinary`
#[inline(always)]
fn r2798<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    elements(p, b, FieldType::new(mysql::TYPE_SET))
}

/// `StringType: jsonType`
#[inline(always)]
fn r2799<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut tp = P::new(FieldType::new(mysql::TYPE_JSON));
    tp.set_decimal(0);
    tp.set_charset("binary");
    tp.set_collate("binary");
    Ok(Val::FieldType(tp))
}

/// `StringType: uuid`
#[inline(always)]
fn r2800<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    if !p.options.enable_maria_db {
        let e = errs::ERR_SYNTAX.plain();
        p.append_error(e);
        return Err(Abort);
    }
    let mut tp = P::new(FieldType::new(mysql::TYPE_STRING));
    tp.set_flen(36);
    Ok(Val::FieldType(tp))
}

/// `StringType: long Varchar OptCharsetWithOptBinary`
#[inline(always)]
fn r2801<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut tp = P::new(FieldType::new(mysql::TYPE_MEDIUM_BLOB));
    tp.set_charset(&p.peek::<P<OptBinary>>(b + 2)?.charset);
    if same(&p.peek::<P<OptBinary>>(b + 2)?.charset, "binary") {
        tp.add_flag(mysql::BINARY_FLAG);
        tp.set_collate("binary");
    }
    if p.peek::<P<OptBinary>>(b + 2)?.is_binary {
        tp.add_flag(mysql::BINARY_FLAG);
    }
    Ok(Val::FieldType(tp))
}

/// `StringType: long OptCharsetWithOptBinary`
#[inline(always)]
fn r2802<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut tp = P::new(FieldType::new(mysql::TYPE_MEDIUM_BLOB));
    tp.set_charset(&p.peek::<P<OptBinary>>(b + 1)?.charset);
    if same(&p.peek::<P<OptBinary>>(b + 1)?.charset, "binary") {
        tp.add_flag(mysql::BINARY_FLAG);
        tp.set_collate("binary");
    }
    if p.peek::<P<OptBinary>>(b + 1)?.is_binary {
        tp.add_flag(mysql::BINARY_FLAG);
    }
    Ok(Val::FieldType(tp))
}

/// `GeometryTypeName: geometry`
#[inline(always)]
fn r2805<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::GeometryType(GeometryType::Geometry))
}

/// `GeometrySubtypeName: point`
#[inline(always)]
fn r2807<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::GeometryType(GeometryType::Point))
}

/// `GeometrySubtypeName: lineString`
#[inline(always)]
fn r2808<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::GeometryType(GeometryType::LineString))
}

/// `GeometrySubtypeName: polygon`
#[inline(always)]
fn r2809<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::GeometryType(GeometryType::Polygon))
}

/// `GeometrySubtypeName: multiPoint`
#[inline(always)]
fn r2810<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::GeometryType(GeometryType::MultiPoint))
}

/// `GeometrySubtypeName: multiLineString`
#[inline(always)]
fn r2811<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::GeometryType(GeometryType::MultiLineString))
}

/// `GeometrySubtypeName: multiPolygon`
#[inline(always)]
fn r2812<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::GeometryType(GeometryType::MultiPolygon))
}

/// `GeometrySubtypeName: geometryCollection`
#[inline(always)]
fn r2813<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::GeometryType(GeometryType::GeometryCollection))
}

/// `BlobType: tinyblobType`
#[inline(always)]
fn r2834<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut tp = P::new(FieldType::new(mysql::TYPE_TINY_BLOB));
    Ok(Val::FieldType(tp))
}

/// `BlobType: blobType OptFieldLen`
#[inline(always)]
fn r2835<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut tp = P::new(FieldType::new(mysql::TYPE_BLOB));
    tp.set_flen(*p.peek::<i64>(b + 1)?);
    Ok(Val::FieldType(tp))
}

/// `BlobType: mediumblobType`
#[inline(always)]
fn r2836<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut tp = P::new(FieldType::new(mysql::TYPE_MEDIUM_BLOB));
    Ok(Val::FieldType(tp))
}

/// `BlobType: longblobType`
#[inline(always)]
fn r2837<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut tp = P::new(FieldType::new(mysql::TYPE_LONG_BLOB));
    Ok(Val::FieldType(tp))
}

/// `OptCharsetWithOptBinary: ascii`
#[inline(always)]
fn r2844<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::OptBinary(P::new(OptBinary {
        is_binary: false,
        charset: Str::from_static("latin1"),
    })))
}

/// `OptCharsetWithOptBinary: unicodeSym`
#[inline(always)]
fn r2845<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    // The character set ucs2 is known, but not supported.
    p.append_error(errs::ERR_UNKNOWN_CHARACTER_SET.with(&[Arg::S(b"ucs2")]));
    Err(Abort)
}

/// `OptCharsetWithOptBinary: byteType`
#[inline(always)]
fn r2846<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::OptBinary(P::new(OptBinary {
        is_binary: false,
        charset: Str::from_static("binary"),
    })))
}

/// `DateAndTimeType: dateType`
#[inline(always)]
fn r2847<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut tp = P::new(FieldType::new(mysql::TYPE_DATE));
    Ok(Val::FieldType(tp))
}

/// `DateAndTimeType: datetimeType OptFieldLen`
#[inline(always)]
fn r2848<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut tp = P::new(FieldType::new(mysql::TYPE_DATETIME));
    tp.set_flen(19);
    tp.set_decimal(*p.peek::<i64>(b + 1)?);
    if tp.get_decimal() > 0 {
        let n = ((tp.get_flen() + 1) + tp.get_decimal());
        tp.set_flen(n);
    }
    Ok(Val::FieldType(tp))
}

/// `DateAndTimeType: timestampType OptFieldLen`
#[inline(always)]
fn r2849<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut tp = P::new(FieldType::new(mysql::TYPE_TIMESTAMP));
    tp.set_flen(19);
    tp.set_decimal(*p.peek::<i64>(b + 1)?);
    if tp.get_decimal() > 0 {
        let n = ((tp.get_flen() + 1) + tp.get_decimal());
        tp.set_flen(n);
    }
    Ok(Val::FieldType(tp))
}

/// `DateAndTimeType: timeType OptFieldLen`
#[inline(always)]
fn r2850<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut tp = P::new(FieldType::new(mysql::TYPE_DURATION));
    tp.set_flen(10);
    tp.set_decimal(*p.peek::<i64>(b + 1)?);
    if tp.get_decimal() > 0 {
        let n = ((tp.get_flen() + 1) + tp.get_decimal());
        tp.set_flen(n);
    }
    Ok(Val::FieldType(tp))
}

/// `DateAndTimeType: Year OptFieldLen FieldOpts`
#[inline(always)]
fn r2851<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut tp = P::new(FieldType::new(mysql::TYPE_YEAR));
    tp.set_flen(*p.peek::<i64>(b + 1)?);
    if tp.get_flen() != -1 && tp.get_flen() != 4 {
        let e = errs::ERR_INVALID_YEAR_COLUMN_LENGTH.with(&[]);
        p.append_error(e);
        return Err(Abort);
    }
    Ok(Val::FieldType(tp))
}

/// `FieldLen: '(' LengthNum ')'`
#[inline(always)]
fn r2852<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Int(((*p.peek::<u64>(b + 1)?) as i64)))
}

/// `OptFieldLen: `
#[inline(always)]
fn r2853<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Int(-1))
}

/// `FieldOpt: unsigned`
#[inline(always)]
fn r2855<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::TypeOpt(P::new(TypeOpt {
        is_unsigned: true,
        ..Default::default()
    })))
}

/// `FieldOpt: signed`
#[inline(always)]
fn r2856<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::TypeOpt(P::new(TypeOpt {
        is_unsigned: false,
        ..Default::default()
    })))
}

/// `FieldOpt: zerofill`
#[inline(always)]
fn r2857<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::TypeOpt(P::new(TypeOpt {
        is_zerofill: true,
        is_unsigned: true,
    })))
}

/// `FieldOpts: `
#[inline(always)]
fn r2858<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::TypeOptList(Vec::new()))
}

/// `FieldOpts: FieldOpts FieldOpt`
#[inline(always)]
fn r2859<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::TypeOptList(pushed(
        p.get::<Vec<TypeOpt>>(b)?,
        p.get::<P<TypeOpt>>(b + 1)?.into_inner(),
    )))
}

/// `FloatOpt: `
#[inline(always)]
fn r2860<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::FloatOpt(P::new(FloatOpt {
        flen: -1,
        decimal: -1,
    })))
}

/// `FloatOpt: FieldLen`
#[inline(always)]
fn r2861<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::FloatOpt(P::new(FloatOpt {
        flen: *p.peek::<i64>(b)?,
        decimal: -1,
    })))
}

/// `Precision: '(' LengthNum ',' LengthNum ')'`
#[inline(always)]
fn r2863<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::FloatOpt(P::new(FloatOpt {
        flen: ((*p.peek::<u64>(b + 1)?) as i64),
        decimal: ((*p.peek::<u64>(b + 3)?) as i64),
    })))
}

/// `OptVectorElementType: `
#[inline(always)]
fn r2866<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::VectorElementType(P::new(VectorElementType {
        tp: mysql::TYPE_FLOAT,
    })))
}

/// `OptVectorElementType: '<' doubleType '>'`
#[inline(always)]
fn r2868<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::VectorElementType(P::new(VectorElementType {
        tp: mysql::TYPE_DOUBLE,
    })))
}

/// `OptBinary: `
#[inline(always)]
fn r2869<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::OptBinary(P::new(OptBinary {
        is_binary: false,
        charset: Str::new(),
    })))
}

/// `OptBinary: binaryType OptCharset`
#[inline(always)]
fn r2870<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::OptBinary(P::new(OptBinary {
        is_binary: true,
        charset: p.ident(b + 1)?,
    })))
}

/// `OptBinary: CharsetKw CharsetName OptBinMod`
#[inline(always)]
fn r2871<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::OptBinary(P::new(OptBinary {
        is_binary: *p.peek::<bool>(b + 2)?,
        charset: p.ident(b + 1)?,
    })))
}

/// `TextString: stringLit`
#[inline(always)]
fn r2881<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::TextString(P::new(TextString {
        value: p.ident(b)?,
        ..Default::default()
    })))
}

/// `TextString: hexLit`
#[inline(always)]
fn r2882<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::TextString(P::new(TextString {
        value: Str::new_from(p.peek::<Value>(b)?.to_bytes()),
        is_binary_literal: true,
    })))
}

/// `TextStringList: TextString`
#[inline(always)]
fn r2884<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::TextStringList(vec![
        p.get::<P<TextString>>(b)?.into_inner(),
    ]))
}

/// `TextStringList: TextStringList ',' TextString`
#[inline(always)]
fn r2885<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::TextStringList(pushed(
        p.get::<Vec<TextString>>(b)?,
        p.get::<P<TextString>>(b + 2)?.into_inner(),
    )))
}

/// `UpdateStmt: WithClause UpdateStmtNoWith`
#[inline(always)]
fn r2892<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut u = p.get::<P<UpdateStmt>>(b + 1)?;
    u.with = Some(p.get::<P<WithClause>>(b)?);
    Ok(Val::Stmt(Stmt::from(u)))
}

/// `UpdateStmtNoWith: update TableOptimizerHintsOpt PriorityOpt IgnoreOptional TableRef set AssignmentList WhereClauseOptional OrderByOptional LimitClause ReturningClause`
#[inline(always)]
fn r2893<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(UpdateStmt {
        priority: p.get(b + 2)?,
        table_refs: P::new(TableRefsClause {
            table_refs: Some(table_refs(p.get(b + 4)?)),
        }),
        list: p.get(b + 6)?,
        ignore_err: p.get(b + 3)?,
        table_hints: p.get_opt(b + 1)?.unwrap_or_default(),
        where_: p.get_opt(b + 7)?,
        order: p.get_opt(b + 8)?,
        limit: p.get_opt(b + 9)?,
        returning: p.get_opt(b + 10)?.unwrap_or_default(),
        multiple_table: false,
        with: None,
        text: Text::default(),
    }))))
}

/// `UpdateStmtNoWith: update TableOptimizerHintsOpt PriorityOpt IgnoreOptional TableRefs set AssignmentList WhereClauseOptional ReturningClause`
#[inline(always)]
fn r2894<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut st = P::new(UpdateStmt {
        priority: *p.peek::<PriorityEnum>(b + 2)?,
        table_refs: P::new(TableRefsClause {
            table_refs: Some(p.get::<P<Join>>(b + 4)?),
        }),
        list: p.get::<Vec<Assignment>>(b + 6)?,
        ignore_err: *p.peek::<bool>(b + 3)?,
        where_: Default::default(),
        order: Default::default(),
        limit: Default::default(),
        multiple_table: Default::default(),
        table_hints: Default::default(),
        with: Default::default(),
        returning: Default::default(),
        text: Text::default(),
    });
    if !p.is_nil(b + 1) {
        st.table_hints = p.get::<Vec<TableOptimizerHint>>(b + 1)?;
    }
    if !p.is_nil(b + 7) {
        st.where_ = Some(p.get::<Expr>(b + 7)?);
    }
    if !p.is_nil(b + 8) {
        st.returning = p.get::<Vec<SelectField>>(b + 8)?;
    }
    Ok(Val::Stmt(Stmt::from(st)))
}

/// `UseStmt: use DBName`
#[inline(always)]
fn r2895<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(UseStmt {
        db_name: p.ident(b + 1)?,
        ..Default::default()
    }))))
}

/// `CreateUserStmt: create user IfNotExists UserSpecList RequireClauseOpt ConnectionOptions PasswordOrLockOptions CommentOrAttributeOption ResourceGroupNameOption`
#[inline(always)]
fn r2899<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut ret = P::new(CreateUserStmt {
        is_create_role: false,
        if_not_exists: *p.peek::<bool>(b + 2)?,
        specs: p.get::<Vec<UserSpec>>(b + 3)?,
        auth_token_or_tls_options: p.get::<Vec<AuthTokenOrTLSOption>>(b + 4)?,
        resource_options: p.get::<Vec<ResourceOption>>(b + 5)?,
        password_or_lock_options: p.get::<Vec<PasswordOrLockOption>>(b + 6)?,
        ..Default::default()
    });
    if !p.is_nil(b + 7) {
        ret.comment_or_attribute_option = Some(p.get::<P<CommentOrAttributeOption>>(b + 7)?);
    }
    if !p.is_nil(b + 8) {
        ret.resource_group_name_option = Some(p.get::<P<ResourceGroupNameOption>>(b + 8)?);
    }
    Ok(Val::Stmt(Stmt::from(ret)))
}

/// `CreateRoleStmt: create role IfNotExists RoleSpecList`
#[inline(always)]
fn r2900<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(CreateUserStmt {
        is_create_role: true,
        if_not_exists: *p.peek::<bool>(b + 2)?,
        specs: p.get::<Vec<UserSpec>>(b + 3)?,
        ..Default::default()
    }))))
}

/// `AlterUserStmt: alter user IfExists AlterUserSpecList RequireClauseOpt ConnectionOptions AlterPasswordOrLockOptions CommentOrAttributeOption ResourceGroupNameOption`
#[inline(always)]
fn r2901<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut ret = P::new(AlterUserStmt {
        if_exists: *p.peek::<bool>(b + 2)?,
        specs: p.get::<Vec<UserSpec>>(b + 3)?,
        auth_token_or_tls_options: p.get::<Vec<AuthTokenOrTLSOption>>(b + 4)?,
        resource_options: p.get::<Vec<ResourceOption>>(b + 5)?,
        password_or_lock_options: p.get::<Vec<PasswordOrLockOption>>(b + 6)?,
        ..Default::default()
    });
    if !p.is_nil(b + 7) {
        ret.comment_or_attribute_option = Some(p.get::<P<CommentOrAttributeOption>>(b + 7)?);
    }
    if !p.is_nil(b + 8) {
        ret.resource_group_name_option = Some(p.get::<P<ResourceGroupNameOption>>(b + 8)?);
    }
    Ok(Val::Stmt(Stmt::from(ret)))
}

/// `AlterUserStmt: alter user IfExists user '(' ')' identified by AuthString`
#[inline(always)]
fn r2902<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut auth = P::new(AuthOption {
        auth_string: p.ident(b + 8)?,
        by_auth_string: true,
        ..Default::default()
    });
    Ok(Val::Stmt(Stmt::from(P::new(AlterUserStmt {
        if_exists: *p.peek::<bool>(b + 2)?,
        current_auth: Some(auth),
        ..Default::default()
    }))))
}

/// `AlterUserStmt: alter user IfExists user '(' ')' identified by AuthString retain current password`
#[inline(always)]
fn r2903<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut auth = P::new(AuthOption {
        auth_string: p.ident(b + 8)?,
        by_auth_string: true,
        ..Default::default()
    });
    Ok(Val::Stmt(Stmt::from(P::new(AlterUserStmt {
        if_exists: *p.peek::<bool>(b + 2)?,
        current_auth: Some(auth),
        current_dual_password_option: DualPasswordOptionType::RetainCurrent,
        ..Default::default()
    }))))
}

/// `AlterUserStmt: alter user IfExists user '(' ')' discard old password`
#[inline(always)]
fn r2904<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(AlterUserStmt {
        if_exists: *p.peek::<bool>(b + 2)?,
        current_dual_password_option: DualPasswordOptionType::DiscardOld,
        ..Default::default()
    }))))
}

/// `AlterInstanceStmt: alter instance InstanceOption`
#[inline(always)]
fn r2905<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(p.get::<P<AlterInstanceStmt>>(b + 2)?)))
}

/// `AlterRangeStmt: alter rangeKwd Identifier PlacementPolicyOption`
#[inline(always)]
fn r2906<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut option = p.get::<P<PlacementOption>>(b + 3)?;
    Ok(Val::Stmt(Stmt::from(P::new(AlterRangeStmt {
        range_name: p.ci(b + 2)?,
        placement_option: option,
        text: Text::default(),
    }))))
}

/// `InstanceOption: reload tls`
#[inline(always)]
fn r2907<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::AlterInstanceStmt(P::new(AlterInstanceStmt {
        reload_tls: true,
        ..Default::default()
    })))
}

/// `InstanceOption: reload tls no rollback on errorKwd`
#[inline(always)]
fn r2908<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::AlterInstanceStmt(P::new(AlterInstanceStmt {
        reload_tls: true,
        no_rollback_on_error: true,
        ..Default::default()
    })))
}

/// `UserSpec: Username AuthOption`
#[inline(always)]
fn r2909<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut user_spec = P::new(UserSpec {
        user: p.get::<P<UserIdentity>>(b)?,
        auth_opt: Default::default(),
        dual_password_option: Default::default(),
        is_role: Default::default(),
    });
    if !p.is_nil(b + 1) {
        user_spec.auth_opt = Some(p.get::<P<AuthOption>>(b + 1)?);
    }
    Ok(Val::UserSpec(user_spec))
}

/// `UserSpecList: UserSpec`
#[inline(always)]
fn r2910<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::UserSpecList(vec![
        p.get::<P<UserSpec>>(b)?.into_inner(),
    ]))
}

/// `UserSpecList: UserSpecList ',' UserSpec`
#[inline(always)]
fn r2911<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::UserSpecList(pushed(
        p.get::<Vec<UserSpec>>(b)?,
        p.get::<P<UserSpec>>(b + 2)?.into_inner(),
    )))
}

/// `AlterUserSpec: Username AuthOptionWithPassword retain current password`
#[inline(always)]
fn r2913<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::UserSpec(P::new(UserSpec {
        user: p.get::<P<UserIdentity>>(b)?,
        auth_opt: Some(p.get::<P<AuthOption>>(b + 1)?),
        dual_password_option: DualPasswordOptionType::RetainCurrent,
        is_role: Default::default(),
    })))
}

/// `AlterUserSpec: Username discard old password`
#[inline(always)]
fn r2914<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::UserSpec(P::new(UserSpec {
        user: p.get::<P<UserIdentity>>(b)?,
        dual_password_option: DualPasswordOptionType::DiscardOld,
        auth_opt: Default::default(),
        is_role: Default::default(),
    })))
}

/// `AuthOptionWithPassword: identified by AuthString`
#[inline(always)]
fn r2917<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::AuthOption(P::new(AuthOption {
        auth_string: p.ident(b + 2)?,
        by_auth_string: true,
        ..Default::default()
    })))
}

/// `AuthOptionWithPassword: identified with AuthPlugin by AuthString`
#[inline(always)]
fn r2918<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::AuthOption(P::new(AuthOption {
        auth_plugin: p.ident(b + 2)?,
        auth_string: p.ident(b + 4)?,
        by_auth_string: true,
        ..Default::default()
    })))
}

/// `ConnectionOptions: `
#[inline(always)]
fn r2919<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut l = Vec::new();
    Ok(Val::ResourceOptionList(l))
}

/// `ConnectionOptions: with ConnectionOptionList`
#[inline(always)]
fn r2920<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut yy = Val::None;
    yy = p.raw(b + 1).clone();
    let mut need_warning = false;
    for mut option in p.get::<Vec<ResourceOption>>(b + 1)? {
        {
            let tag = option.type_;
            if tag == 4 {
            } else {
                need_warning = true;
            }
        }
    }
    if need_warning {
        let e = p.errorf("TiDB does not support WITH ConnectionOptions but MAX_USER_CONNECTIONS now, they would be parsed but ignored.", &[]);
        p.append_error(e);
        p.last_error_as_warn();
    }
    Ok(yy)
}

/// `ConnectionOptionList: ConnectionOption`
#[inline(always)]
fn r2921<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::ResourceOptionList(vec![
        p.get::<P<ResourceOption>>(b)?.into_inner(),
    ]))
}

/// `ConnectionOptionList: ConnectionOptionList ConnectionOption`
#[inline(always)]
fn r2922<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut l = p.get::<Vec<ResourceOption>>(b)?;
    l.push(p.get::<P<ResourceOption>>(b + 1)?.into_inner());
    Ok(Val::ResourceOptionList(l))
}

/// `ConnectionOption: maxQueriesPerHour Int64Num`
#[inline(always)]
fn r2923<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::ResourceOption(P::new(ResourceOption {
        type_: 1,
        count: *p.peek::<i64>(b + 1)?,
    })))
}

/// `ConnectionOption: maxUpdatesPerHour Int64Num`
#[inline(always)]
fn r2924<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::ResourceOption(P::new(ResourceOption {
        type_: 2,
        count: *p.peek::<i64>(b + 1)?,
    })))
}

/// `ConnectionOption: maxConnectionsPerHour Int64Num`
#[inline(always)]
fn r2925<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::ResourceOption(P::new(ResourceOption {
        type_: 3,
        count: *p.peek::<i64>(b + 1)?,
    })))
}

/// `ConnectionOption: maxUserConnections Int64Num`
#[inline(always)]
fn r2926<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::ResourceOption(P::new(ResourceOption {
        type_: 4,
        count: *p.peek::<i64>(b + 1)?,
    })))
}

/// `RequireClauseOpt: `
#[inline(always)]
fn r2927<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::AuthTokenOrTLSOptionList(Vec::new()))
}

/// `RequireClause: require none`
#[inline(always)]
fn r2929<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut t = P::new(AuthTokenOrTLSOption {
        type_: AuthTokenOrTLSOptionType::TlsNone,
        ..Default::default()
    });
    Ok(Val::AuthTokenOrTLSOptionList(vec![t.into_inner()]))
}

/// `RequireClause: require ssl`
#[inline(always)]
fn r2930<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut t = P::new(AuthTokenOrTLSOption {
        type_: AuthTokenOrTLSOptionType::Ssl,
        ..Default::default()
    });
    Ok(Val::AuthTokenOrTLSOptionList(vec![t.into_inner()]))
}

/// `RequireClause: require x509`
#[inline(always)]
fn r2931<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut t = P::new(AuthTokenOrTLSOption {
        type_: AuthTokenOrTLSOptionType::X509,
        ..Default::default()
    });
    Ok(Val::AuthTokenOrTLSOptionList(vec![t.into_inner()]))
}

/// `RequireList: RequireListElement`
#[inline(always)]
fn r2933<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::AuthTokenOrTLSOptionList(vec![
        p.get::<P<AuthTokenOrTLSOption>>(b)?.into_inner(),
    ]))
}

/// `RequireList: RequireList and RequireListElement`
#[inline(always)]
fn r2934<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut l = p.get::<Vec<AuthTokenOrTLSOption>>(b)?;
    l.push(p.get::<P<AuthTokenOrTLSOption>>(b + 2)?.into_inner());
    Ok(Val::AuthTokenOrTLSOptionList(l))
}

/// `RequireList: RequireList RequireListElement`
#[inline(always)]
fn r2935<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut l = p.get::<Vec<AuthTokenOrTLSOption>>(b)?;
    l.push(p.get::<P<AuthTokenOrTLSOption>>(b + 1)?.into_inner());
    Ok(Val::AuthTokenOrTLSOptionList(l))
}

/// `RequireListElement: issuer stringLit`
#[inline(always)]
fn r2936<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::AuthTokenOrTLSOption(P::new(AuthTokenOrTLSOption {
        type_: AuthTokenOrTLSOptionType::Issuer,
        value: p.ident(b + 1)?,
    })))
}

/// `RequireListElement: subject stringLit`
#[inline(always)]
fn r2937<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::AuthTokenOrTLSOption(P::new(AuthTokenOrTLSOption {
        type_: AuthTokenOrTLSOptionType::Subject,
        value: p.ident(b + 1)?,
    })))
}

/// `RequireListElement: cipher stringLit`
#[inline(always)]
fn r2938<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::AuthTokenOrTLSOption(P::new(AuthTokenOrTLSOption {
        type_: AuthTokenOrTLSOptionType::Cipher,
        value: p.ident(b + 1)?,
    })))
}

/// `RequireListElement: san stringLit`
#[inline(always)]
fn r2939<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::AuthTokenOrTLSOption(P::new(AuthTokenOrTLSOption {
        type_: AuthTokenOrTLSOptionType::SAN,
        value: p.ident(b + 1)?,
    })))
}

/// `RequireListElement: tokenIssuer stringLit`
#[inline(always)]
fn r2940<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::AuthTokenOrTLSOption(P::new(AuthTokenOrTLSOption {
        type_: AuthTokenOrTLSOptionType::TokenIssuer,
        value: p.ident(b + 1)?,
    })))
}

/// `CommentOrAttributeOption: comment stringLit`
#[inline(always)]
fn r2942<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::CommentOrAttributeOption(P::new(
        CommentOrAttributeOption {
            type_: 14,
            value: p.ident(b + 1)?,
        },
    )))
}

/// `CommentOrAttributeOption: attribute stringLit`
#[inline(always)]
fn r2943<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::CommentOrAttributeOption(P::new(
        CommentOrAttributeOption {
            type_: 15,
            value: p.ident(b + 1)?,
        },
    )))
}

/// `ResourceGroupNameOption: resource group ResourceGroupName`
#[inline(always)]
fn r2945<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::ResourceGroupNameOption(P::new(
        ResourceGroupNameOption {
            value: p.ident(b + 2)?,
        },
    )))
}

/// `AlterPasswordOrLockOptions: `
#[inline(always)]
fn r2946<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::PasswordOrLockOptionList(Vec::new()))
}

/// `AlterPasswordOrLockOptionList: AlterPasswordOrLockOption`
#[inline(always)]
fn r2948<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::PasswordOrLockOptionList(vec![
        p.get::<P<PasswordOrLockOption>>(b)?.into_inner(),
    ]))
}

/// `AlterPasswordOrLockOptionList: AlterPasswordOrLockOptionList AlterPasswordOrLockOption`
#[inline(always)]
fn r2949<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut l = p.get::<Vec<PasswordOrLockOption>>(b)?;
    l.push(p.get::<P<PasswordOrLockOption>>(b + 1)?.into_inner());
    Ok(Val::PasswordOrLockOptionList(l))
}

/// `AlterPasswordOrLockOption: account unlock`
#[inline(always)]
fn r2950<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::PasswordOrLockOption(P::new(PasswordOrLockOption {
        type_: 10,
        ..Default::default()
    })))
}

/// `AlterPasswordOrLockOption: account lock`
#[inline(always)]
fn r2951<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::PasswordOrLockOption(P::new(PasswordOrLockOption {
        type_: 9,
        ..Default::default()
    })))
}

/// `AlterPasswordOrLockOption: password history defaultKwd`
#[inline(always)]
fn r2952<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::PasswordOrLockOption(P::new(PasswordOrLockOption {
        type_: 6,
        ..Default::default()
    })))
}

/// `AlterPasswordOrLockOption: password history NUM`
#[inline(always)]
fn r2953<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::PasswordOrLockOption(P::new(PasswordOrLockOption {
        type_: 5,
        count: *p.peek::<i64>(b + 2)?,
    })))
}

/// `AlterPasswordOrLockOption: password reuse interval defaultKwd`
#[inline(always)]
fn r2954<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::PasswordOrLockOption(P::new(PasswordOrLockOption {
        type_: 8,
        ..Default::default()
    })))
}

/// `AlterPasswordOrLockOption: password reuse interval NUM day`
#[inline(always)]
fn r2955<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::PasswordOrLockOption(P::new(PasswordOrLockOption {
        type_: 7,
        count: *p.peek::<i64>(b + 3)?,
    })))
}

/// `AlterPasswordOrLockOption: password expire`
#[inline(always)]
fn r2956<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::PasswordOrLockOption(P::new(PasswordOrLockOption {
        type_: 1,
        ..Default::default()
    })))
}

/// `AlterPasswordOrLockOption: password expire interval Int64Num day`
#[inline(always)]
fn r2957<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::PasswordOrLockOption(P::new(PasswordOrLockOption {
        type_: 4,
        count: *p.peek::<i64>(b + 3)?,
    })))
}

/// `AlterPasswordOrLockOption: password expire never`
#[inline(always)]
fn r2958<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::PasswordOrLockOption(P::new(PasswordOrLockOption {
        type_: 3,
        ..Default::default()
    })))
}

/// `AlterPasswordOrLockOption: password expire defaultKwd`
#[inline(always)]
fn r2959<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::PasswordOrLockOption(P::new(PasswordOrLockOption {
        type_: 2,
        ..Default::default()
    })))
}

/// `AlterPasswordOrLockOption: failedLoginAttempts Int64Num`
#[inline(always)]
fn r2960<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::PasswordOrLockOption(P::new(PasswordOrLockOption {
        type_: 11,
        count: *p.peek::<i64>(b + 1)?,
    })))
}

/// `AlterPasswordOrLockOption: passwordLockTime Int64Num`
#[inline(always)]
fn r2961<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::PasswordOrLockOption(P::new(PasswordOrLockOption {
        type_: 12,
        count: *p.peek::<i64>(b + 1)?,
    })))
}

/// `AlterPasswordOrLockOption: passwordLockTime unbounded`
#[inline(always)]
fn r2962<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::PasswordOrLockOption(P::new(PasswordOrLockOption {
        type_: 13,
        ..Default::default()
    })))
}

/// `AlterPasswordOrLockOption: password require current defaultKwd`
#[inline(always)]
fn r2963<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::PasswordOrLockOption(P::new(PasswordOrLockOption {
        type_: 16,
        ..Default::default()
    })))
}

/// `AuthOption: identified with AuthPlugin`
#[inline(always)]
fn r2971<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::AuthOption(P::new(AuthOption {
        auth_plugin: p.ident(b + 2)?,
        ..Default::default()
    })))
}

/// `AuthOption: identified with AuthPlugin as HashString`
#[inline(always)]
fn r2973<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::AuthOption(P::new(AuthOption {
        auth_plugin: p.ident(b + 2)?,
        hash_string: p.ident(b + 4)?,
        by_hash_string: true,
        ..Default::default()
    })))
}

/// `AuthOption: identified by password HashString`
#[inline(always)]
fn r2974<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::AuthOption(P::new(AuthOption {
        auth_plugin: Str::from_static("mysql_native_password"),
        hash_string: p.ident(b + 3)?,
        by_hash_string: true,
        ..Default::default()
    })))
}

/// `HashString: hexLit`
#[inline(always)]
fn r2977<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Str(Str::new_from(p.peek::<Value>(b)?.to_bytes())))
}

/// `RoleSpec: Rolename`
#[inline(always)]
fn r2978<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut role = p.get::<P<RoleIdentity>>(b)?;
    let mut role_spec = P::new(UserSpec {
        user: P::new(UserIdentity {
            username: role.username.clone(),
            hostname: role.into_inner().hostname,
            ..Default::default()
        }),
        is_role: true,
        auth_opt: Default::default(),
        dual_password_option: Default::default(),
    });
    Ok(Val::UserSpec(role_spec))
}

/// `CreateBindingStmt: create GlobalScope binding forKwd BindableStmt using BindableStmt`
#[inline(always)]
fn r2989<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut start_offset = p.start_offset(b + 4);
    let mut end_offset = p.start_offset(b + 5);
    let mut origin_stmt = p.get_opt::<Stmt>(b + 4)?;
    let src = p.src_at(start_offset, end_offset)?.trim();
    let text = p.text_of(src);
    if let Some(x) = nn!(origin_stmt.as_mut()).text_mut() {
        *x = text;
    };
    start_offset = p.start_offset(b + 6);
    let mut hinted_stmt = p.get_opt::<Stmt>(b + 6)?;
    let src = p.src_at(start_offset, p.src.len() as i64)?.trim();
    let text = p.text_of(src);
    if let Some(x) = nn!(hinted_stmt.as_mut()).text_mut() {
        *x = text;
    };
    let mut x = P::new(CreateBindingStmt {
        origin_node: origin_stmt,
        hinted_node: hinted_stmt,
        global_scope: *p.peek::<bool>(b + 1)?,
        ..Default::default()
    });
    Ok(Val::Stmt(Stmt::from(x)))
}

/// `CreateBindingStmt: create GlobalScope binding using BindableStmt`
#[inline(always)]
fn r2990<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    // Both nodes are the same in Go, so both have the text.
    let mut hinted_stmt = p.get::<Stmt>(b + 4)?;
    let src = p.src_at(p.start_offset(b + 4), p.src.len() as i64)?.trim();
    let text = p.text_of(src);
    if let Some(t) = hinted_stmt.text_mut() {
        *t = text;
    }
    Ok(Val::Stmt(Stmt::from(P::new(CreateBindingStmt {
        origin_node: Some(hinted_stmt.clone()),
        hinted_node: Some(hinted_stmt),
        global_scope: *p.peek::<bool>(b + 1)?,
        ..Default::default()
    }))))
}

/// `CreateBindingStmt: create GlobalScope binding from history using plan digest StringLitOrUserVariableList`
#[inline(always)]
fn r2991<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut x = P::new(CreateBindingStmt {
        global_scope: *p.peek::<bool>(b + 1)?,
        plan_digests: p.get::<Vec<StringOrUserVar>>(b + 8)?,
        ..Default::default()
    });
    Ok(Val::Stmt(Stmt::from(x)))
}

/// `StringLitOrUserVariableList: StringLitOrUserVariable`
#[inline(always)]
fn r2992<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::StringOrUserVarList(vec![
        p.get::<P<StringOrUserVar>>(b)?.into_inner(),
    ]))
}

/// `StringLitOrUserVariableList: StringLitOrUserVariableList ',' StringLitOrUserVariable`
#[inline(always)]
fn r2993<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::StringOrUserVarList(pushed(
        p.get::<Vec<StringOrUserVar>>(b)?,
        p.get::<P<StringOrUserVar>>(b + 2)?.into_inner(),
    )))
}

/// `StringLitOrUserVariable: stringLit`
#[inline(always)]
fn r2994<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::StringOrUserVar(P::new(StringOrUserVar {
        string_lit: p.ident(b)?,
        ..Default::default()
    })))
}

/// `StringLitOrUserVariable: UserVariable`
#[inline(always)]
fn r2995<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::StringOrUserVar(P::new(StringOrUserVar {
        user_var: Some(p.get::<P<VariableExpr>>(b)?),
        ..Default::default()
    })))
}

/// `DropBindingStmt: drop GlobalScope binding forKwd BindableStmt`
#[inline(always)]
fn r2996<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut start_offset = p.start_offset(b + 4);
    let mut origin_stmt = p.get_opt::<Stmt>(b + 4)?;
    let src = p.src_at(start_offset, p.src.len() as i64)?.trim();
    let text = p.text_of(src);
    if let Some(x) = nn!(origin_stmt.as_mut()).text_mut() {
        *x = text;
    };
    let mut x = P::new(DropBindingStmt {
        origin_node: origin_stmt,
        global_scope: *p.peek::<bool>(b + 1)?,
        ..Default::default()
    });
    Ok(Val::Stmt(Stmt::from(x)))
}

/// `DropBindingStmt: drop GlobalScope binding forKwd BindableStmt using BindableStmt`
#[inline(always)]
fn r2997<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut start_offset = p.start_offset(b + 4);
    let mut end_offset = p.start_offset(b + 5);
    let mut origin_stmt = p.get_opt::<Stmt>(b + 4)?;
    let src = p.src_at(start_offset, end_offset)?.trim();
    let text = p.text_of(src);
    if let Some(x) = nn!(origin_stmt.as_mut()).text_mut() {
        *x = text;
    };
    start_offset = p.start_offset(b + 6);
    let mut hinted_stmt = p.get_opt::<Stmt>(b + 6)?;
    let src = p.src_at(start_offset, p.src.len() as i64)?.trim();
    let text = p.text_of(src);
    if let Some(x) = nn!(hinted_stmt.as_mut()).text_mut() {
        *x = text;
    };
    let mut x = P::new(DropBindingStmt {
        origin_node: origin_stmt,
        hinted_node: hinted_stmt,
        global_scope: *p.peek::<bool>(b + 1)?,
        ..Default::default()
    });
    Ok(Val::Stmt(Stmt::from(x)))
}

/// `DropBindingStmt: drop GlobalScope binding forKwd sql digest StringLitOrUserVariableList`
#[inline(always)]
fn r2998<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut x = P::new(DropBindingStmt {
        global_scope: *p.peek::<bool>(b + 1)?,
        sql_digests: p.get::<Vec<StringOrUserVar>>(b + 6)?,
        ..Default::default()
    });
    Ok(Val::Stmt(Stmt::from(x)))
}

/// `SetBindingStmt: set binding BindingStatusType forKwd BindableStmt`
#[inline(always)]
fn r2999<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut start_offset = p.start_offset(b + 4);
    let mut origin_stmt = p.get_opt::<Stmt>(b + 4)?;
    let src = p.src_at(start_offset, p.src.len() as i64)?.trim();
    let text = p.text_of(src);
    if let Some(x) = nn!(origin_stmt.as_mut()).text_mut() {
        *x = text;
    };
    let mut x = P::new(SetBindingStmt {
        binding_status_type: *p.peek::<BindingStatusType>(b + 2)?,
        origin_node: origin_stmt,
        ..Default::default()
    });
    Ok(Val::Stmt(Stmt::from(x)))
}

/// `SetBindingStmt: set binding BindingStatusType forKwd BindableStmt using BindableStmt`
#[inline(always)]
fn r3000<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut start_offset = p.start_offset(b + 4);
    let mut end_offset = p.start_offset(b + 5);
    let mut origin_stmt = p.get_opt::<Stmt>(b + 4)?;
    let src = p.src_at(start_offset, end_offset)?.trim();
    let text = p.text_of(src);
    if let Some(x) = nn!(origin_stmt.as_mut()).text_mut() {
        *x = text;
    };
    start_offset = p.start_offset(b + 6);
    let mut hinted_stmt = p.get_opt::<Stmt>(b + 6)?;
    let src = p.src_at(start_offset, p.src.len() as i64)?.trim();
    let text = p.text_of(src);
    if let Some(x) = nn!(hinted_stmt.as_mut()).text_mut() {
        *x = text;
    };
    let mut x = P::new(SetBindingStmt {
        binding_status_type: *p.peek::<BindingStatusType>(b + 2)?,
        origin_node: origin_stmt,
        hinted_node: hinted_stmt,
        ..Default::default()
    });
    Ok(Val::Stmt(Stmt::from(x)))
}

/// `SetBindingStmt: set binding BindingStatusType forKwd sql digest stringLit`
#[inline(always)]
fn r3001<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut x = P::new(SetBindingStmt {
        binding_status_type: *p.peek::<BindingStatusType>(b + 2)?,
        sql_digest: p.ident(b + 6)?,
        ..Default::default()
    });
    Ok(Val::Stmt(Stmt::from(x)))
}

/// `RecommendIndexStmt: recommend index returnKwd result forKwd stringLit RecommendIndexOptionListOpt`
#[inline(always)]
fn r3002<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut x = P::new(RecommendIndexStmt {
        action: Str::from_static("return"),
        sql: p.ident(b + 5)?,
        options: p.get::<Vec<RecommendIndexOption>>(b + 6)?,
        ..Default::default()
    });
    Ok(Val::Stmt(Stmt::from(x)))
}

/// `RecommendIndexStmt: recommend index run forKwd stringLit RecommendIndexOptionListOpt`
#[inline(always)]
fn r3003<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut x = P::new(RecommendIndexStmt {
        action: Str::from_static("run"),
        sql: p.ident(b + 4)?,
        options: p.get::<Vec<RecommendIndexOption>>(b + 5)?,
        ..Default::default()
    });
    Ok(Val::Stmt(Stmt::from(x)))
}

/// `RecommendIndexStmt: recommend index run RecommendIndexOptionListOpt`
#[inline(always)]
fn r3004<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut x = P::new(RecommendIndexStmt {
        action: Str::from_static("run"),
        options: p.get::<Vec<RecommendIndexOption>>(b + 3)?,
        ..Default::default()
    });
    Ok(Val::Stmt(Stmt::from(x)))
}

/// `RecommendIndexStmt: recommend index show option`
#[inline(always)]
fn r3005<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut x = P::new(RecommendIndexStmt {
        action: Str::from_static("show"),
        ..Default::default()
    });
    Ok(Val::Stmt(Stmt::from(x)))
}

/// `RecommendIndexStmt: recommend index apply NUM`
#[inline(always)]
fn r3006<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut x = P::new(RecommendIndexStmt {
        action: Str::from_static("apply"),
        id: *p.peek::<i64>(b + 3)?,
        ..Default::default()
    });
    Ok(Val::Stmt(Stmt::from(x)))
}

/// `RecommendIndexStmt: recommend index ignore NUM`
#[inline(always)]
fn r3007<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut x = P::new(RecommendIndexStmt {
        action: Str::from_static("ignore"),
        id: *p.peek::<i64>(b + 3)?,
        ..Default::default()
    });
    Ok(Val::Stmt(Stmt::from(x)))
}

/// `RecommendIndexStmt: recommend index set RecommendIndexOptionList`
#[inline(always)]
fn r3008<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut x = P::new(RecommendIndexStmt {
        action: Str::from_static("set"),
        options: p.get::<Vec<RecommendIndexOption>>(b + 3)?,
        ..Default::default()
    });
    Ok(Val::Stmt(Stmt::from(x)))
}

/// `RecommendIndexOptionListOpt: `
#[inline(always)]
fn r3009<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::RecommendIndexOptionList(Vec::new()))
}

/// `RecommendIndexOptionListOpt: with RecommendIndexOptionList`
#[inline(always)]
fn r3010<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::RecommendIndexOptionList(
        p.get::<Vec<RecommendIndexOption>>(b + 1)?,
    ))
}

/// `RecommendIndexOptionList: RecommendIndexOption`
#[inline(always)]
fn r3011<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::RecommendIndexOptionList(vec![
        p.get::<RecommendIndexOption>(b)?,
    ]))
}

/// `RecommendIndexOptionList: RecommendIndexOptionList ',' RecommendIndexOption`
#[inline(always)]
fn r3012<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::RecommendIndexOptionList(pushed(
        p.get::<Vec<RecommendIndexOption>>(b)?,
        p.get::<RecommendIndexOption>(b + 2)?,
    )))
}

/// `RecommendIndexOption: Identifier eq Literal`
#[inline(always)]
fn r3013<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut yy = Val::None;
    yy = Val::RecommendIndexOption(P::new(RecommendIndexOption {
        option: p.ident(b)?,
        value: {
            let v = Val::Expr(p.get::<Expr>(b + 2)?);
            p.value_expr(v)?
        },
    }));
    Ok(yy)
}

/// `GrantStmt: grant RoleOrPrivElemList on ObjectType PrivLevel to UserSpecList RequireClauseOpt WithGrantOptionOpt`
#[inline(always)]
fn r3014<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut p_ = match convert_to_priv(p.get::<Vec<RoleOrPriv>>(b + 1)?) {
        Ok(v) => v,
        Err(err) => {
            let e = err;
            p.append_error(e);
            return Err(Abort);
        }
    };
    Ok(Val::Stmt(Stmt::from(P::new(GrantStmt {
        privs: p_,
        object_type: *p.peek::<ObjectTypeType>(b + 3)?,
        level: p.get::<P<GrantLevel>>(b + 4)?,
        users: p.get::<Vec<UserSpec>>(b + 6)?,
        auth_token_or_tls_options: p.get::<Vec<AuthTokenOrTLSOption>>(b + 7)?,
        with_grant: *p.peek::<bool>(b + 8)?,
        text: Text::default(),
    }))))
}

/// `GrantProxyStmt: grant proxy on Username to UsernameList WithGrantOptionOpt`
#[inline(always)]
fn r3015<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(GrantProxyStmt {
        local_user: p.get::<P<UserIdentity>>(b + 3)?,
        external_users: p.get::<Vec<UserIdentity>>(b + 5)?,
        with_grant: *p.peek::<bool>(b + 6)?,
        text: Text::default(),
    }))))
}

/// `GrantRoleStmt: grant RoleOrPrivElemList to UsernameList`
#[inline(always)]
fn r3016<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut r = match convert_to_role(p.get::<Vec<RoleOrPriv>>(b + 1)?) {
        Ok(v) => v,
        Err(err) => {
            let e = err;
            p.append_error(e);
            return Err(Abort);
        }
    };
    Ok(Val::Stmt(Stmt::from(P::new(GrantRoleStmt {
        roles: r,
        users: p.get::<Vec<UserIdentity>>(b + 3)?,
        ..Default::default()
    }))))
}

/// `ExtendedPriv: ExtendedPriv ExtendedPrivName`
#[inline(always)]
fn r3024<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::StrList(pushed(p.get::<Vec<Str>>(b)?, p.ident(b + 1)?)))
}

/// `RoleOrPrivElem: create masking policy`
#[inline(always)]
fn r3036<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::RoleOrPriv(P::new(RoleOrPriv {
        symbols: Str::from_static("CREATE MASKING POLICY"),
        ..Default::default()
    })))
}

/// `RoleOrPrivElem: alter masking policy`
#[inline(always)]
fn r3037<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::RoleOrPriv(P::new(RoleOrPriv {
        symbols: Str::from_static("ALTER MASKING POLICY"),
        ..Default::default()
    })))
}

/// `RoleOrPrivElem: drop masking policy`
#[inline(always)]
fn r3038<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::RoleOrPriv(P::new(RoleOrPriv {
        symbols: Str::from_static("DROP MASKING POLICY"),
        ..Default::default()
    })))
}

/// `RoleOrPrivElem: PrivElem`
#[inline(always)]
fn r3039<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::RoleOrPriv(P::new(RoleOrPriv {
        node: Some(role_node(p.take(b))?),
        ..Default::default()
    })))
}

/// `RoleOrPrivElem: ExtendedPriv`
#[inline(always)]
fn r3041<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::RoleOrPriv(P::new(RoleOrPriv {
        symbols: join(p.peek::<Vec<Str>>(b)?, " "),
        ..Default::default()
    })))
}

/// `RoleOrPrivElem: load from s3`
#[inline(always)]
fn r3042<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::RoleOrPriv(P::new(RoleOrPriv {
        symbols: Str::from_static("LOAD FROM S3"),
        ..Default::default()
    })))
}

/// `RoleOrPrivElem: selectKwd into s3`
#[inline(always)]
fn r3043<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::RoleOrPriv(P::new(RoleOrPriv {
        symbols: Str::from_static("SELECT INTO S3"),
        ..Default::default()
    })))
}

/// `RoleOrPrivElemList: RoleOrPrivElem`
#[inline(always)]
fn r3044<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::RoleOrPrivList(vec![
        p.get::<P<RoleOrPriv>>(b)?.into_inner(),
    ]))
}

/// `RoleOrPrivElemList: RoleOrPrivElemList ',' RoleOrPrivElem`
#[inline(always)]
fn r3045<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::RoleOrPrivList(pushed(
        p.get::<Vec<RoleOrPriv>>(b)?,
        p.get::<P<RoleOrPriv>>(b + 2)?.into_inner(),
    )))
}

/// `PrivElem: PrivType`
#[inline(always)]
fn r3046<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::PrivElem(P::new(PrivElem {
        priv_: *p.peek::<PrivilegeType>(b)?,
        ..Default::default()
    })))
}

/// `PrivElem: PrivType '(' ColumnNameList ')'`
#[inline(always)]
fn r3047<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::PrivElem(P::new(PrivElem {
        priv_: *p.peek::<PrivilegeType>(b)?,
        cols: p.get::<Vec<ColumnName>>(b + 2)?,
        ..Default::default()
    })))
}

/// `PrivType: all`
#[inline(always)]
fn r3048<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::PrivilegeType(PrivilegeType::AllPriv))
}

/// `PrivType: alter`
#[inline(always)]
fn r3050<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::PrivilegeType(PrivilegeType::AlterPriv))
}

/// `PrivType: create`
#[inline(always)]
fn r3051<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::PrivilegeType(PrivilegeType::CreatePriv))
}

/// `PrivType: create user`
#[inline(always)]
fn r3052<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::PrivilegeType(PrivilegeType::CreateUserPriv))
}

/// `PrivType: create tablespace`
#[inline(always)]
fn r3053<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::PrivilegeType(PrivilegeType::CreateTablespacePriv))
}

/// `PrivType: trigger`
#[inline(always)]
fn r3054<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::PrivilegeType(PrivilegeType::TriggerPriv))
}

/// `PrivType: deleteKwd`
#[inline(always)]
fn r3055<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::PrivilegeType(PrivilegeType::DeletePriv))
}

/// `PrivType: drop`
#[inline(always)]
fn r3056<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::PrivilegeType(PrivilegeType::DropPriv))
}

/// `PrivType: process`
#[inline(always)]
fn r3057<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::PrivilegeType(PrivilegeType::ProcessPriv))
}

/// `PrivType: execute`
#[inline(always)]
fn r3058<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::PrivilegeType(PrivilegeType::ExecutePriv))
}

/// `PrivType: index`
#[inline(always)]
fn r3059<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::PrivilegeType(PrivilegeType::IndexPriv))
}

/// `PrivType: insert`
#[inline(always)]
fn r3060<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::PrivilegeType(PrivilegeType::InsertPriv))
}

/// `PrivType: selectKwd`
#[inline(always)]
fn r3061<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::PrivilegeType(PrivilegeType::SelectPriv))
}

/// `PrivType: super`
#[inline(always)]
fn r3062<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::PrivilegeType(PrivilegeType::SuperPriv))
}

/// `PrivType: show databases`
#[inline(always)]
fn r3063<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::PrivilegeType(PrivilegeType::ShowDBPriv))
}

/// `PrivType: update`
#[inline(always)]
fn r3064<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::PrivilegeType(PrivilegeType::UpdatePriv))
}

/// `PrivType: grant option`
#[inline(always)]
fn r3065<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::PrivilegeType(PrivilegeType::GrantPriv))
}

/// `PrivType: references`
#[inline(always)]
fn r3066<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::PrivilegeType(PrivilegeType::ReferencesPriv))
}

/// `PrivType: replication slave`
#[inline(always)]
fn r3067<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::PrivilegeType(PrivilegeType::ReplicationSlavePriv))
}

/// `PrivType: replication client`
#[inline(always)]
fn r3068<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::PrivilegeType(PrivilegeType::ReplicationClientPriv))
}

/// `PrivType: binlog monitor`
#[inline(always)]
fn r3069<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut yy = Val::None;
    if p.options.enable_maria_db {
        yy = Val::PrivilegeType(PrivilegeType::ReplicationClientPriv);
    } else {
        let e = errs::ERR_SYNTAX.plain();
        p.append_error(e);
        return Err(Abort);
    }
    Ok(yy)
}

/// `PrivType: usage`
#[inline(always)]
fn r3070<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::PrivilegeType(PrivilegeType::UsagePriv))
}

/// `PrivType: reload`
#[inline(always)]
fn r3071<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::PrivilegeType(PrivilegeType::ReloadPriv))
}

/// `PrivType: file`
#[inline(always)]
fn r3072<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::PrivilegeType(PrivilegeType::FilePriv))
}

/// `PrivType: config`
#[inline(always)]
fn r3073<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::PrivilegeType(PrivilegeType::ConfigPriv))
}

/// `PrivType: create temporary tables`
#[inline(always)]
fn r3074<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::PrivilegeType(PrivilegeType::CreateTMPTablePriv))
}

/// `PrivType: lock tables`
#[inline(always)]
fn r3075<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::PrivilegeType(PrivilegeType::LockTablesPriv))
}

/// `PrivType: create view`
#[inline(always)]
fn r3076<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::PrivilegeType(PrivilegeType::CreateViewPriv))
}

/// `PrivType: show view`
#[inline(always)]
fn r3077<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::PrivilegeType(PrivilegeType::ShowViewPriv))
}

/// `PrivType: operate view`
#[inline(always)]
fn r3078<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::PrivilegeType(PrivilegeType::OperateViewPriv))
}

/// `PrivType: create role`
#[inline(always)]
fn r3079<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::PrivilegeType(PrivilegeType::CreateRolePriv))
}

/// `PrivType: drop role`
#[inline(always)]
fn r3080<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::PrivilegeType(PrivilegeType::DropRolePriv))
}

/// `PrivType: create routine`
#[inline(always)]
fn r3081<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::PrivilegeType(PrivilegeType::CreateRoutinePriv))
}

/// `PrivType: alter routine`
#[inline(always)]
fn r3082<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::PrivilegeType(PrivilegeType::AlterRoutinePriv))
}

/// `PrivType: event`
#[inline(always)]
fn r3083<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::PrivilegeType(PrivilegeType::EventPriv))
}

/// `PrivType: shutdown`
#[inline(always)]
fn r3084<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::PrivilegeType(PrivilegeType::ShutdownPriv))
}

/// `ObjectType: `
#[inline(always)]
fn r3085<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::ObjectTypeType(ObjectTypeType::None))
}

/// `ObjectType: tableKwd`
#[inline(always)]
fn r3086<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::ObjectTypeType(ObjectTypeType::Table))
}

/// `ObjectType: function`
#[inline(always)]
fn r3087<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::ObjectTypeType(ObjectTypeType::Function))
}

/// `ObjectType: procedure`
#[inline(always)]
fn r3088<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::ObjectTypeType(ObjectTypeType::Procedure))
}

/// `PrivLevel: '*'`
#[inline(always)]
fn r3089<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::GrantLevel(P::new(GrantLevel {
        level: GrantLevelType::DB,
        ..Default::default()
    })))
}

/// `PrivLevel: '*' '.' '*'`
#[inline(always)]
fn r3090<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::GrantLevel(P::new(GrantLevel {
        level: GrantLevelType::Global,
        ..Default::default()
    })))
}

/// `PrivLevel: Identifier '.' '*'`
#[inline(always)]
fn r3091<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::GrantLevel(P::new(GrantLevel {
        level: GrantLevelType::DB,
        db_name: p.ident(b)?,
        ..Default::default()
    })))
}

/// `PrivLevel: Identifier '.' Identifier`
#[inline(always)]
fn r3092<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::GrantLevel(P::new(GrantLevel {
        level: GrantLevelType::Table,
        db_name: p.ident(b)?,
        table_name: p.ident(b + 2)?,
    })))
}

/// `PrivLevel: Identifier`
#[inline(always)]
fn r3093<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::GrantLevel(P::new(GrantLevel {
        level: GrantLevelType::Table,
        table_name: p.ident(b)?,
        ..Default::default()
    })))
}

/// `RevokeStmt: revoke RoleOrPrivElemList on ObjectType PrivLevel from UserSpecList`
#[inline(always)]
fn r3094<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut p_ = match convert_to_priv(p.get::<Vec<RoleOrPriv>>(b + 1)?) {
        Ok(v) => v,
        Err(err) => {
            let e = err;
            p.append_error(e);
            return Err(Abort);
        }
    };
    Ok(Val::Stmt(Stmt::from(P::new(RevokeStmt {
        privs: p_,
        object_type: *p.peek::<ObjectTypeType>(b + 3)?,
        level: p.get::<P<GrantLevel>>(b + 4)?,
        users: p.get::<Vec<UserSpec>>(b + 6)?,
        text: Text::default(),
    }))))
}

/// `RevokeRoleStmt: revoke RoleOrPrivElemList from UsernameList`
#[inline(always)]
fn r3095<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut yy = Val::None;
    if is_revoke_all_grant(p.peek::<Vec<RoleOrPriv>>(b + 1)?) {
        let mut users: Vec<UserSpec> = Default::default();
        for mut u in p.get::<Vec<UserIdentity>>(b + 3)? {
            users.push(UserSpec {
                user: P::new(u),
                auth_opt: Default::default(),
                dual_password_option: Default::default(),
                is_role: Default::default(),
            });
        }
        yy = Val::Stmt(Stmt::from(P::new(RevokeStmt {
            privs: vec![
                PrivElem {
                    priv_: PrivilegeType::AllPriv,
                    ..Default::default()
                },
                PrivElem {
                    priv_: PrivilegeType::GrantPriv,
                    ..Default::default()
                },
            ],
            object_type: ObjectTypeType::None,
            level: P::new(GrantLevel {
                level: GrantLevelType::Global,
                ..Default::default()
            }),
            users: users,
            text: Text::default(),
        })));
    } else {
        let mut r = match convert_to_role(p.get::<Vec<RoleOrPriv>>(b + 1)?) {
            Ok(v) => v,
            Err(err) => {
                let e = err;
                p.append_error(e);
                return Err(Abort);
            }
        };
        yy = Val::Stmt(Stmt::from(P::new(RevokeRoleStmt {
            roles: r,
            users: p.get::<Vec<UserIdentity>>(b + 3)?,
            ..Default::default()
        })));
    }
    Ok(yy)
}

/// `LoadDataStmt: load data LowPriorityOpt LocalOpt infile stringLit FormatOpt DuplicateOpt into tableKwd TableName CharsetOpt Fields Lines IgnoreLines ColumnNameOrUserVarListOptWithBrackets LoadDataSetSpecOpt LoadDataOptionListOpt`
#[inline(always)]
fn r3096<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut x = P::new(LoadDataStmt {
        low_priority: *p.peek::<bool>(b + 2)?,
        file_loc_ref: FileLocRefTp::ServerOrRemote,
        path: p.ident(b + 5)?,
        format: p.get_opt::<Option<Str>>(b + 6)?.flatten(),
        on_duplicate: *p.peek::<OnDuplicateKeyHandlingType>(b + 7)?,
        table: p.get::<P<TableName>>(b + 10)?,
        charset: p.get_opt::<Option<Str>>(b + 11)?.flatten(),
        fields_info: p.get_opt::<P<FieldsClause>>(b + 12)?,
        lines_info: p.get_opt::<P<LinesClause>>(b + 13)?,
        ignore_lines: p.get_opt::<Option<u64>>(b + 14)?.flatten(),
        columns_and_user_vars: p.get::<Vec<ColumnNameOrUserVar>>(b + 15)?,
        column_assignments: p.get::<Vec<Assignment>>(b + 16)?,
        options: p.get::<Vec<LoadDataOpt>>(b + 17)?,
        columns: Default::default(),
        text: Text::default(),
    });
    if !p.is_nil(b + 3) {
        x.file_loc_ref = FileLocRefTp::Client;
        if x.on_duplicate == OnDuplicateKeyHandlingType::Error {
            x.on_duplicate = OnDuplicateKeyHandlingType::Ignore;
        }
    }
    let mut columns = Vec::new();
    for v in &x.columns_and_user_vars {
        if v.column_name.is_some() {
            columns.push(nn!(v.column_name.clone()).into_inner());
        }
    }
    x.columns = columns;
    Ok(Val::Stmt(Stmt::from(x)))
}

/// `FormatOpt: `
#[inline(always)]
fn r3099<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::OptStr(None))
}

/// `FormatOpt: format stringLit`
#[inline(always)]
fn r3100<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut str = p.ident(b + 1)?;
    Ok(Val::OptStr(Some(str)))
}

/// `IgnoreLines: `
#[inline(always)]
fn r3101<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::OptUint64(None))
}

/// `IgnoreLines: ignore NUM lines`
#[inline(always)]
fn r3102<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut v = get_uint64_from_num(p.raw(b + 1));
    Ok(Val::OptUint64(Some(v)))
}

/// `CharsetOpt: character set CharsetName`
#[inline(always)]
fn r3104<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut v = p.ident(b + 2)?;
    Ok(Val::OptStr(Some(v)))
}

/// `Fields: `
#[inline(always)]
fn r3107<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(None.map_or(Val::None, Val::FieldsClause))
}

/// `Fields: FieldsOrColumns FieldItemList`
#[inline(always)]
fn r3108<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut fields_clause = P::new(FieldsClause::default());
    let mut field_items = p.get::<Vec<FieldItem>>(b + 1)?;
    for mut item in field_items {
        {
            let tag = item.type_;
            if tag == 0 {
                fields_clause.terminated = Some(item.value);
            } else if tag == 1 {
                fields_clause.enclosed = Some(item.value.clone());
                fields_clause.opt_enclosed = item.opt_enclosed;
            } else if tag == 2 {
                fields_clause.escaped = Some(item.value);
            } else if tag == 3 {
                fields_clause.defined_null_by = Some(item.value.clone());
                fields_clause.null_value_opt_enclosed = item.opt_enclosed;
            }
        }
    }
    Ok(Val::FieldsClause(fields_clause))
}

/// `FieldItemList: FieldItemList FieldItem`
#[inline(always)]
fn r3111<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut field_items = p.get::<Vec<FieldItem>>(b)?;
    Ok(Val::FieldItemList(pushed(
        field_items,
        p.get::<P<FieldItem>>(b + 1)?.into_inner(),
    )))
}

/// `FieldItemList: FieldItem`
#[inline(always)]
fn r3112<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::FieldItemList(vec![
        p.get::<P<FieldItem>>(b)?.into_inner(),
    ]))
}

/// `FieldItem: terminated by FieldTerminator`
#[inline(always)]
fn r3113<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::FieldItem(P::new(FieldItem {
        type_: 0,
        value: p.ident(b + 2)?,
        ..Default::default()
    })))
}

/// `FieldItem: optionallyEnclosedBy FieldTerminator`
#[inline(always)]
fn r3114<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut str = p.ident(b + 1)?;
    if !same(&str, "\\") && str.len() > 1 {
        let e = errs::ERR_WRONG_FIELD_TERMINATORS.with(&[]);
        p.append_error(e);
        return Err(Abort);
    }
    Ok(Val::FieldItem(P::new(FieldItem {
        type_: 1,
        value: str,
        opt_enclosed: true,
    })))
}

/// `FieldItem: enclosed by FieldTerminator`
#[inline(always)]
fn r3115<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut str = p.ident(b + 2)?;
    if !same(&str, "\\") && str.len() > 1 {
        let e = errs::ERR_WRONG_FIELD_TERMINATORS.with(&[]);
        p.append_error(e);
        return Err(Abort);
    }
    Ok(Val::FieldItem(P::new(FieldItem {
        type_: 1,
        value: str,
        ..Default::default()
    })))
}

/// `FieldItem: escaped by FieldTerminator`
#[inline(always)]
fn r3116<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut str = p.ident(b + 2)?;
    if !same(&str, "\\") && str.len() > 1 {
        let e = errs::ERR_WRONG_FIELD_TERMINATORS.with(&[]);
        p.append_error(e);
        return Err(Abort);
    }
    Ok(Val::FieldItem(P::new(FieldItem {
        type_: 2,
        value: str,
        ..Default::default()
    })))
}

/// `FieldItem: defined null by TextString`
#[inline(always)]
fn r3117<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::FieldItem(P::new(FieldItem {
        type_: 3,
        value: p.get::<P<TextString>>(b + 3)?.into_inner().value,
        ..Default::default()
    })))
}

/// `FieldItem: defined null by TextString optionally enclosed`
#[inline(always)]
fn r3118<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::FieldItem(P::new(FieldItem {
        type_: 3,
        value: p.get::<P<TextString>>(b + 3)?.into_inner().value,
        opt_enclosed: true,
    })))
}

/// `Lines: `
#[inline(always)]
fn r3122<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(None.map_or(Val::None, Val::LinesClause))
}

/// `Lines: lines Starting LinesTerminated`
#[inline(always)]
fn r3123<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::LinesClause(P::new(LinesClause {
        starting: p.get_opt::<Option<Str>>(b + 1)?.flatten(),
        terminated: p.get_opt::<Option<Str>>(b + 2)?.flatten(),
    })))
}

/// `Starting: starting by FieldTerminator`
#[inline(always)]
fn r3125<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut s = p.ident(b + 2)?;
    Ok(Val::OptStr(Some(s)))
}

/// `LoadDataSetSpecOpt: `
#[inline(always)]
fn r3128<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::AssignmentList(Vec::new()))
}

/// `LoadDataSetList: LoadDataSetList ',' LoadDataSetItem`
#[inline(always)]
fn r3130<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut l = p.get::<Vec<Assignment>>(b)?;
    Ok(Val::AssignmentList(pushed(
        l,
        p.get::<P<Assignment>>(b + 2)?.into_inner(),
    )))
}

/// `LoadDataSetItem: SimpleIdent eq ExprOrDefault`
#[inline(always)]
fn r3132<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Assignment(P::new(Assignment {
        column: p.get::<P<ColumnNameExpr>>(b)?.into_inner().name,
        expr: p.get::<Expr>(b + 2)?,
    })))
}

/// `LoadDataOptionListOpt: `
#[inline(always)]
fn r3133<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::LoadDataOptList(Vec::new()))
}

/// `LoadDataOptionListOpt: with LoadDataOptionList`
#[inline(always)]
fn r3134<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::LoadDataOptList(p.get::<Vec<LoadDataOpt>>(b + 1)?))
}

/// `LoadDataOptionList: LoadDataOption`
#[inline(always)]
fn r3135<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::LoadDataOptList(vec![
        p.get::<P<LoadDataOpt>>(b)?.into_inner(),
    ]))
}

/// `LoadDataOptionList: LoadDataOptionList ',' LoadDataOption`
#[inline(always)]
fn r3136<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::LoadDataOptList(pushed(
        p.get::<Vec<LoadDataOpt>>(b)?,
        p.get::<P<LoadDataOpt>>(b + 2)?.into_inner(),
    )))
}

/// `LoadDataOption: identifier`
#[inline(always)]
fn r3137<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::LoadDataOpt(P::new(LoadDataOpt {
        name: to_lower(p.ident_ref(b)?),
        ..Default::default()
    })))
}

/// `LoadDataOption: identifier eq SignedLiteral`
#[inline(always)]
fn r3138<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::LoadDataOpt(P::new(LoadDataOpt {
        name: to_lower(p.ident_ref(b)?),
        value: Some(p.get::<Expr>(b + 2)?),
    })))
}

/// `ImportIntoStmt: importKwd into TableName ColumnNameOrUserVarListOptWithBrackets LoadDataSetSpecOpt from stringLit FormatOpt LoadDataOptionListOpt`
#[inline(always)]
fn r3139<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(ImportIntoStmt {
        table: p.get::<P<TableName>>(b + 2)?,
        columns_and_user_vars: p.get::<Vec<ColumnNameOrUserVar>>(b + 3)?,
        column_assignments: p.get::<Vec<Assignment>>(b + 4)?,
        path: p.ident(b + 6)?,
        format: p.get_opt::<Option<Str>>(b + 7)?.flatten(),
        options: p.get::<Vec<LoadDataOpt>>(b + 8)?,
        select: Default::default(),
        text: Text::default(),
    }))))
}

/// `ImportIntoStmt: importKwd into TableName ColumnNameOrUserVarListOptWithBrackets LoadDataSetSpecOpt from ImportFromSelectStmt LoadDataOptionListOpt`
#[inline(always)]
fn r3140<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut st = P::new(ImportIntoStmt {
        table: p.get::<P<TableName>>(b + 2)?,
        columns_and_user_vars: p.get::<Vec<ColumnNameOrUserVar>>(b + 3)?,
        select: Some(p.get::<ResultSet>(b + 6)?),
        options: p.get::<Vec<LoadDataOpt>>(b + 7)?,
        column_assignments: Default::default(),
        path: Default::default(),
        format: Default::default(),
        text: Text::default(),
    });
    for cu in &st.columns_and_user_vars {
        if cu.column_name.is_none() {
            let e = p.errorf(
                "Cannot use user variable(%s) in IMPORT INTO FROM SELECT statement.",
                &[Arg::S(bytes(&nn!(cu.user_var.as_ref()).name))],
            );
            p.append_error(e);
            return Err(Abort);
        }
    }
    if !p.peek::<Vec<Assignment>>(b + 4)?.is_empty() {
        let e = p.errorf(
            "Cannot use SET clause in IMPORT INTO FROM SELECT statement.",
            &[],
        );
        p.append_error(e);
        return Err(Abort);
    }
    Ok(Val::Stmt(Stmt::from(st)))
}

/// `ImportFromSelectStmt: SubSelect`
#[inline(always)]
fn r3144<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut sel: Option<ResultSet> = Default::default();
    match p.get::<P<SubqueryExpr>>(b)?.into_inner().query {
        ResultSet::Select(mut x) => {
            x.is_in_braces = true;
            sel = Some(ResultSet::from(x));
        }
        ResultSet::SetOpr(mut x) => {
            x.is_in_braces = true;
            sel = Some(ResultSet::from(x));
        }
        _ => {}
    }
    Ok(Val::Stmt(nn!(Stmt::try_from(nn!(sel)).ok())))
}

/// `UnlockTablesStmt: unlock TablesTerminalSym`
#[inline(always)]
fn r3145<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(UnlockTablesStmt::default()))))
}

/// `LockTablesStmt: lock TablesTerminalSym TableLockList`
#[inline(always)]
fn r3146<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(LockTablesStmt {
        table_locks: p.get::<Vec<TableLock>>(b + 2)?,
        ..Default::default()
    }))))
}

/// `TableLock: TableName LockType`
#[inline(always)]
fn r3149<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::TableLock(P::new(TableLock {
        table: p.get::<P<TableName>>(b)?,
        type_: *p.peek::<TableLockType>(b + 1)?,
    })))
}

/// `LockType: read`
#[inline(always)]
fn r3150<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::TableLockType(TableLockType::Read))
}

/// `LockType: read local`
#[inline(always)]
fn r3151<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::TableLockType(TableLockType::ReadLocal))
}

/// `LockType: write`
#[inline(always)]
fn r3152<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::TableLockType(TableLockType::Write))
}

/// `LockType: write local`
#[inline(always)]
fn r3153<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::TableLockType(TableLockType::WriteLocal))
}

/// `TableLockList: TableLock`
#[inline(always)]
fn r3154<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::TableLockList(vec![p.get::<TableLock>(b)?]))
}

/// `TableLockList: TableLockList ',' TableLock`
#[inline(always)]
fn r3155<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::TableLockList(pushed(
        p.get::<Vec<TableLock>>(b)?,
        p.get::<TableLock>(b + 2)?,
    )))
}

/// `NonTransactionalDMLStmt: batch OptionalShardColumn limit NUM DryRunOptions ShardableStmt`
#[inline(always)]
fn r3156<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(NonTransactionalDMLStmt {
        dry_run: *p.peek::<i64>(b + 4)?,
        shard_column: p.get_opt::<P<ColumnName>>(b + 1)?,
        limit: get_uint64_from_num(p.raw(b + 3)),
        dml_stmt: p.get::<Stmt>(b + 5)?,
        text: Text::default(),
    }))))
}

/// `OptionalShardColumn: `
#[inline(always)]
fn r3164<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(None.map_or(Val::None, Val::ColumnName))
}

/// `OptionalShardColumn: on ColumnName`
#[inline(always)]
fn r3165<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::ColumnName(p.get::<P<ColumnName>>(b + 1)?))
}

/// `OptimizeTableStmt: optimize NoWriteToBinLogAliasOpt TableOrTables TableNameList`
#[inline(always)]
fn r3166<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(OptimizeTableStmt {
        tables: p.get::<Vec<TableName>>(b + 3)?,
        no_write_to_bin_log: *p.peek::<bool>(b + 1)?,
        ..Default::default()
    }))))
}

/// `KillStmt: KillOrKillTiDB NUM`
#[inline(always)]
fn r3167<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(KillStmt {
        connection_id: get_uint64_from_num(p.raw(b + 1)),
        tidb_extension: *p.peek::<bool>(b)?,
        ..Default::default()
    }))))
}

/// `KillStmt: KillOrKillTiDB connection NUM`
#[inline(always)]
fn r3168<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(KillStmt {
        connection_id: get_uint64_from_num(p.raw(b + 2)),
        tidb_extension: *p.peek::<bool>(b)?,
        ..Default::default()
    }))))
}

/// `KillStmt: KillOrKillTiDB query NUM`
#[inline(always)]
fn r3169<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(KillStmt {
        connection_id: get_uint64_from_num(p.raw(b + 2)),
        query: true,
        tidb_extension: *p.peek::<bool>(b)?,
        ..Default::default()
    }))))
}

/// `KillStmt: KillOrKillTiDB BuiltinFunction`
#[inline(always)]
fn r3170<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(KillStmt {
        tidb_extension: *p.peek::<bool>(b)?,
        expr: Some(p.get::<Expr>(b + 1)?),
        ..Default::default()
    }))))
}

/// `LoadStatsStmt: load stats stringLit`
#[inline(always)]
fn r3173<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(LoadStatsStmt {
        path: p.ident(b + 2)?,
        ..Default::default()
    }))))
}

/// `LockStatsStmt: lock stats TableNameList`
#[inline(always)]
fn r3174<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(LockStatsStmt {
        tables: p.get::<Vec<TableName>>(b + 2)?,
        ..Default::default()
    }))))
}

/// `LockStatsStmt: lock stats TableName partition PartitionNameList`
#[inline(always)]
fn r3175<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut x = p.get::<P<TableName>>(b + 2)?;
    x.partition_names = p.get::<Vec<CiStr>>(b + 4)?;
    Ok(Val::Stmt(Stmt::from(P::new(LockStatsStmt {
        tables: vec![x.into_inner()],
        ..Default::default()
    }))))
}

/// `LockStatsStmt: lock stats TableName partition '(' PartitionNameList ')'`
#[inline(always)]
fn r3176<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut x = p.get::<P<TableName>>(b + 2)?;
    x.partition_names = p.get::<Vec<CiStr>>(b + 5)?;
    Ok(Val::Stmt(Stmt::from(P::new(LockStatsStmt {
        tables: vec![x.into_inner()],
        ..Default::default()
    }))))
}

/// `UnlockStatsStmt: unlock stats TableNameList`
#[inline(always)]
fn r3177<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(UnlockStatsStmt {
        tables: p.get::<Vec<TableName>>(b + 2)?,
        ..Default::default()
    }))))
}

/// `UnlockStatsStmt: unlock stats TableName partition PartitionNameList`
#[inline(always)]
fn r3178<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut x = p.get::<P<TableName>>(b + 2)?;
    x.partition_names = p.get::<Vec<CiStr>>(b + 4)?;
    Ok(Val::Stmt(Stmt::from(P::new(UnlockStatsStmt {
        tables: vec![x.into_inner()],
        ..Default::default()
    }))))
}

/// `UnlockStatsStmt: unlock stats TableName partition '(' PartitionNameList ')'`
#[inline(always)]
fn r3179<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut x = p.get::<P<TableName>>(b + 2)?;
    x.partition_names = p.get::<Vec<CiStr>>(b + 5)?;
    Ok(Val::Stmt(Stmt::from(P::new(UnlockStatsStmt {
        tables: vec![x.into_inner()],
        ..Default::default()
    }))))
}

/// `RefreshStatsStmt: refresh stats StatsObjectList RefreshStatsModeOpt RefreshStatsClusterOpt`
#[inline(always)]
fn r3180<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut stmt = P::new(RefreshStatsStmt {
        refresh_objects: p.get::<Vec<StatsObject>>(b + 2)?,
        ..Default::default()
    });
    if p.is::<Option<RefreshStatsMode>>(b + 3) {
        let mut mode = p.get::<Option<RefreshStatsMode>>(b + 3)?;
        stmt.refresh_mode = mode;
    }
    stmt.is_cluster_wide = *p.peek::<bool>(b + 4)?;
    Ok(Val::Stmt(Stmt::from(stmt)))
}

/// `StatsObjectList: StatsObject`
#[inline(always)]
fn r3181<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::StatsObjectList(vec![
        p.get::<P<StatsObject>>(b)?.into_inner(),
    ]))
}

/// `StatsObjectList: StatsObjectList ',' StatsObject`
#[inline(always)]
fn r3182<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::StatsObjectList(pushed(
        p.get::<Vec<StatsObject>>(b)?,
        p.get::<P<StatsObject>>(b + 2)?.into_inner(),
    )))
}

/// `RefreshStatsModeOpt: RefreshStatsMode`
#[inline(always)]
fn r3184<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut mode = *p.peek::<RefreshStatsMode>(b)?;
    Ok(Val::OptRefreshStatsMode(Some(mode)))
}

/// `RefreshStatsMode: full`
#[inline(always)]
fn r3185<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::RefreshStatsMode(RefreshStatsMode::Full))
}

/// `RefreshStatsMode: lite`
#[inline(always)]
fn r3186<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::RefreshStatsMode(RefreshStatsMode::Lite))
}

/// `StatsObject: '*' '.' '*'`
#[inline(always)]
fn r3189<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::StatsObject(P::new(StatsObject {
        stats_object_scope: StatsObjectScopeType::Global,
        ..Default::default()
    })))
}

/// `StatsObject: Identifier '.' '*'`
#[inline(always)]
fn r3190<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::StatsObject(P::new(StatsObject {
        stats_object_scope: StatsObjectScopeType::Database,
        db_name: p.ci(b)?,
        ..Default::default()
    })))
}

/// `StatsObject: Identifier '.' Identifier`
#[inline(always)]
fn r3191<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::StatsObject(P::new(StatsObject {
        stats_object_scope: StatsObjectScopeType::Table,
        db_name: p.ci(b)?,
        table_name: p.ci(b + 2)?,
    })))
}

/// `StatsObject: Identifier`
#[inline(always)]
fn r3192<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::StatsObject(P::new(StatsObject {
        stats_object_scope: StatsObjectScopeType::Table,
        table_name: p.ci(b)?,
        ..Default::default()
    })))
}

/// `CreateAffinityTableGroupStmt: create affinity tableKwd group IfNotExists Identifier partitions LengthNum AffinityTableGroupMemberSlotsOpt`
#[inline(always)]
fn r3193<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut stmt = P::new(CreateAffinityTableGroupStmt {
        if_not_exists: *p.peek::<bool>(b + 4)?,
        group_name: p.ci(b + 5)?,
        partitions: *p.peek::<u64>(b + 7)?,
        ..Default::default()
    });
    if !p.is_nil(b + 8) {
        let mut member_slots = *p.peek::<u64>(b + 8)?;
        stmt.member_slots = Some(member_slots);
    }
    Ok(Val::Stmt(Stmt::from(stmt)))
}

/// `AffinityTableGroupMemberSlotsKwd: identifier`
#[inline(always)]
fn r3196<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut first = byte_at(&p.src, (p.begin as i64));
    if !(equal_fold(p.ident_ref(b)?, "member_slots")) || first == b'`' || first == b'"' {
        let e = p.errorf("syntax error: expected MEMBER_SLOTS", &[]);
        p.append_error(e);
        return Err(Abort);
    }
    Ok(p.take(b))
}

/// `AffinityTableGroupsKwd: identifier`
#[inline(always)]
fn r3198<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut first = byte_at(&p.src, (p.begin as i64));
    if !(equal_fold(p.ident_ref(b)?, "groups")) || first == b'`' || first == b'"' {
        let e = p.errorf("syntax error: expected GROUPS", &[]);
        p.append_error(e);
        return Err(Abort);
    }
    Ok(p.take(b))
}

/// `DropAffinityTableGroupStmt: drop affinity tableKwd group IfExists Identifier`
#[inline(always)]
fn r3199<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(DropAffinityTableGroupStmt {
        if_exists: *p.peek::<bool>(b + 4)?,
        group_name: p.ci(b + 5)?,
        ..Default::default()
    }))))
}

/// `DropPolicyStmt: drop placement policy IfExists PolicyName`
#[inline(always)]
fn r3200<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(DropPlacementPolicyStmt {
        if_exists: *p.peek::<bool>(b + 3)?,
        policy_name: p.ci(b + 4)?,
        ..Default::default()
    }))))
}

/// `CreateResourceGroupStmt: create resource group IfNotExists ResourceGroupName ResourceGroupOptionList`
#[inline(always)]
fn r3201<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(CreateResourceGroupStmt {
        if_not_exists: *p.peek::<bool>(b + 3)?,
        resource_group_name: p.ci(b + 4)?,
        resource_group_option_list: p.get::<Vec<ResourceGroupOption>>(b + 5)?,
        ..Default::default()
    }))))
}

/// `AlterResourceGroupStmt: alter resource group IfExists ResourceGroupName ResourceGroupOptionList`
#[inline(always)]
fn r3202<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(AlterResourceGroupStmt {
        if_exists: *p.peek::<bool>(b + 3)?,
        resource_group_name: p.ci(b + 4)?,
        resource_group_option_list: p.get::<Vec<ResourceGroupOption>>(b + 5)?,
        ..Default::default()
    }))))
}

/// `DropResourceGroupStmt: drop resource group IfExists ResourceGroupName`
#[inline(always)]
fn r3203<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(DropResourceGroupStmt {
        if_exists: *p.peek::<bool>(b + 3)?,
        resource_group_name: p.ci(b + 4)?,
        ..Default::default()
    }))))
}

/// `CreatePolicyStmt: create OrReplace placement policy IfNotExists PolicyName PlacementOptionList`
#[inline(always)]
fn r3204<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(CreatePlacementPolicyStmt {
        or_replace: *p.peek::<bool>(b + 1)?,
        if_not_exists: *p.peek::<bool>(b + 4)?,
        policy_name: p.ci(b + 5)?,
        placement_options: p.get::<Vec<PlacementOption>>(b + 6)?,
        ..Default::default()
    }))))
}

/// `MaskingPolicyStateOpt: `
#[inline(always)]
fn r3205<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::MaskingPolicyState(P::new(MaskingPolicyState {
        enabled: true,
        explicit: false,
    })))
}

/// `MaskingPolicyStateOpt: enable`
#[inline(always)]
fn r3206<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::MaskingPolicyState(P::new(MaskingPolicyState {
        enabled: true,
        explicit: true,
    })))
}

/// `MaskingPolicyStateOpt: disable`
#[inline(always)]
fn r3207<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::MaskingPolicyState(P::new(MaskingPolicyState {
        enabled: false,
        explicit: true,
    })))
}

/// `MaskingPolicyRestrictOnOpt: `
#[inline(always)]
fn r3208<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::MaskingPolicyRestrictOps(
        MaskingPolicyRestrictOps::NONE,
    ))
}

/// `MaskingPolicyRestrictOnOpt: restrict on '(' MaskingPolicyRestrictOperationList ')'`
#[inline(always)]
fn r3209<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::MaskingPolicyRestrictOps(
        *p.peek::<MaskingPolicyRestrictOps>(b + 3)?,
    ))
}

/// `MaskingPolicyRestrictOperationList: MaskingPolicyRestrictOperation`
#[inline(always)]
fn r3211<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::MaskingPolicyRestrictOps(
        *p.peek::<MaskingPolicyRestrictOps>(b)?,
    ))
}

/// `MaskingPolicyRestrictOperationList: MaskingPolicyRestrictOperationList ',' MaskingPolicyRestrictOperation`
#[inline(always)]
fn r3212<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::MaskingPolicyRestrictOps(
        (*p.peek::<MaskingPolicyRestrictOps>(b)? | *p.peek::<MaskingPolicyRestrictOps>(b + 2)?),
    ))
}

/// `MaskingPolicyRestrictOperation: Identifier`
#[inline(always)]
fn r3213<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    match masking_policy_restrict_op(p.ident_ref(b)?) {
        Some(op) => Ok(Val::MaskingPolicyRestrictOps(op)),
        None => {
            p.append_error(p.errorf(
                "unsupported masking policy restrict operation: %s",
                &[Arg::S(p.ident_ref(b)?)],
            ));
            Err(Abort)
        }
    }
}

/// `CreateMaskingPolicyStmt: create OrReplace masking policy IfNotExists PolicyName on TableName '(' Identifier ')' as Expression MaskingPolicyRestrictOnOpt MaskingPolicyStateOpt`
#[inline(always)]
fn r3214<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    if *p.peek::<bool>(b + 1)? && *p.peek::<bool>(b + 4)? {
        let e = p.errorf(
            "'OR REPLACE' and 'IF NOT EXISTS' are mutually exclusive",
            &[],
        );
        p.append_error(e);
        return Err(Abort);
    }
    let mut state = p.get::<P<MaskingPolicyState>>(b + 14)?;
    Ok(Val::Stmt(Stmt::from(P::new(CreateMaskingPolicyStmt {
        or_replace: *p.peek::<bool>(b + 1)?,
        if_not_exists: *p.peek::<bool>(b + 4)?,
        policy_name: p.ci(b + 5)?,
        table: p.get::<P<TableName>>(b + 7)?,
        column: P::new(ColumnName {
            name: p.ci(b + 9)?,
            ..Default::default()
        }),
        expr: p.get::<Expr>(b + 12)?,
        restrict_ops: *p.peek::<MaskingPolicyRestrictOps>(b + 13)?,
        masking_policy_state: state.into_inner(),
        text: Text::default(),
    }))))
}

/// `AlterPolicyStmt: alter placement policy IfExists PolicyName PlacementOptionList`
#[inline(always)]
fn r3215<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(AlterPlacementPolicyStmt {
        if_exists: *p.peek::<bool>(b + 3)?,
        policy_name: p.ci(b + 4)?,
        placement_options: p.get::<Vec<PlacementOption>>(b + 5)?,
        ..Default::default()
    }))))
}

/// `CreateSequenceStmt: create sequence IfNotExists TableName CreateSequenceOptionListOpt CreateSequenceTableOptionListOpt`
#[inline(always)]
fn r3216<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(CreateSequenceStmt {
        if_not_exists: *p.peek::<bool>(b + 2)?,
        name: p.get::<P<TableName>>(b + 3)?,
        seq_options: p.get::<Vec<SequenceOption>>(b + 4)?,
        tbl_options: p.get::<Vec<TableOption>>(b + 5)?,
        text: Text::default(),
    }))))
}

/// `CreateSequenceOptionListOpt: `
#[inline(always)]
fn r3217<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::SequenceOptionList(Vec::new()))
}

/// `SequenceOptionList: SequenceOption`
#[inline(always)]
fn r3219<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::SequenceOptionList(vec![
        p.get::<P<SequenceOption>>(b)?.into_inner(),
    ]))
}

/// `SequenceOptionList: SequenceOptionList SequenceOption`
#[inline(always)]
fn r3220<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::SequenceOptionList(pushed(
        p.get::<Vec<SequenceOption>>(b)?,
        p.get::<P<SequenceOption>>(b + 1)?.into_inner(),
    )))
}

/// `SequenceOption: increment EqOpt SignedNum`
#[inline(always)]
fn r3221<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::SequenceOption(P::new(SequenceOption {
        tp: SequenceOptionType::IncrementBy,
        int_value: *p.peek::<i64>(b + 2)?,
    })))
}

/// `SequenceOption: start EqOpt SignedNum`
#[inline(always)]
fn r3223<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::SequenceOption(P::new(SequenceOption {
        tp: SequenceOptionType::StartWith,
        int_value: *p.peek::<i64>(b + 2)?,
    })))
}

/// `SequenceOption: minValue EqOpt SignedNum`
#[inline(always)]
fn r3225<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::SequenceOption(P::new(SequenceOption {
        tp: SequenceOptionType::MinValue,
        int_value: *p.peek::<i64>(b + 2)?,
    })))
}

/// `SequenceOption: nominvalue`
#[inline(always)]
fn r3226<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::SequenceOption(P::new(SequenceOption {
        tp: SequenceOptionType::NoMinValue,
        ..Default::default()
    })))
}

/// `SequenceOption: maxValue EqOpt SignedNum`
#[inline(always)]
fn r3228<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::SequenceOption(P::new(SequenceOption {
        tp: SequenceOptionType::MaxValue,
        int_value: *p.peek::<i64>(b + 2)?,
    })))
}

/// `SequenceOption: nomaxvalue`
#[inline(always)]
fn r3229<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::SequenceOption(P::new(SequenceOption {
        tp: SequenceOptionType::NoMaxValue,
        ..Default::default()
    })))
}

/// `SequenceOption: cache EqOpt SignedNum`
#[inline(always)]
fn r3231<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::SequenceOption(P::new(SequenceOption {
        tp: SequenceOptionType::Cache,
        int_value: *p.peek::<i64>(b + 2)?,
    })))
}

/// `SequenceOption: nocache`
#[inline(always)]
fn r3232<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::SequenceOption(P::new(SequenceOption {
        tp: SequenceOptionType::NoCache,
        ..Default::default()
    })))
}

/// `SequenceOption: cycle`
#[inline(always)]
fn r3234<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::SequenceOption(P::new(SequenceOption {
        tp: SequenceOptionType::Cycle,
        ..Default::default()
    })))
}

/// `SequenceOption: nocycle`
#[inline(always)]
fn r3235<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::SequenceOption(P::new(SequenceOption {
        tp: SequenceOptionType::NoCycle,
        ..Default::default()
    })))
}

/// `SignedNum: '-' NUM`
#[inline(always)]
fn r3239<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut yy = Val::None;
    let mut unsigned_num = get_uint64_from_num(p.raw(b + 1));
    if unsigned_num > 9223372036854775808 {
        let e = p.errorf("the Signed Value should be at the range of [-9223372036854775808, 9223372036854775807].", &[]);
        p.append_error(e);
        return Err(Abort);
    } else if unsigned_num == 9223372036854775808 {
        let mut signed_one = 1;
        yy = Val::Int64((signed_one << 63));
    } else {
        yy = Val::Int64(-(unsigned_num as i64));
    }
    Ok(yy)
}

/// `DropSequenceStmt: drop sequence IfExists TableNameList`
#[inline(always)]
fn r3240<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(DropSequenceStmt {
        if_exists: *p.peek::<bool>(b + 2)?,
        sequences: p.get::<Vec<TableName>>(b + 3)?,
        ..Default::default()
    }))))
}

/// `AlterSequenceStmt: alter sequence IfExists TableName AlterSequenceOptionList`
#[inline(always)]
fn r3241<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(AlterSequenceStmt {
        if_exists: *p.peek::<bool>(b + 2)?,
        name: p.get::<P<TableName>>(b + 3)?,
        seq_options: p.get::<Vec<SequenceOption>>(b + 4)?,
        text: Text::default(),
    }))))
}

/// `AlterSequenceOption: restart`
#[inline(always)]
fn r3245<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::SequenceOption(P::new(SequenceOption {
        tp: SequenceOptionType::Restart,
        ..Default::default()
    })))
}

/// `AlterSequenceOption: restart EqOpt SignedNum`
#[inline(always)]
fn r3246<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::SequenceOption(P::new(SequenceOption {
        tp: SequenceOptionType::RestartWith,
        int_value: *p.peek::<i64>(b + 2)?,
    })))
}

/// `EncryptionOpt: stringLit`
#[inline(always)]
fn r3248<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    'sw: {
        let tag = p.ident_ref(b)?;
        if same(tag, "Y") || same(tag, "y") {
            let e = p.errorf(
                "The ENCRYPTION clause is parsed but ignored by all storage engines.",
                &[],
            );
            p.append_error(e);
            p.last_error_as_warn();
        } else if same(tag, "N") || same(tag, "n") {
            break 'sw;
        } else {
            let e = errs::ERR_WRONG_VALUE.with(&[
                Arg::S(bytes("argument (should be Y or N)")),
                Arg::S(bytes(p.ident_ref(b)?)),
            ]);
            p.append_error(e);
            return Err(Abort);
        }
    }
    Ok(p.take(b))
}

/// `ValuesStmtList: RowStmt`
#[inline(always)]
fn r3249<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::RowExprList(pushed(
        Vec::new(),
        p.get::<P<RowExpr>>(b)?.into_inner(),
    )))
}

/// `ValuesStmtList: ValuesStmtList ',' RowStmt`
#[inline(always)]
fn r3250<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::RowExprList(pushed(
        p.get::<Vec<RowExpr>>(b)?,
        p.get::<P<RowExpr>>(b + 2)?.into_inner(),
    )))
}

/// `RowStmt: row RowValue`
#[inline(always)]
fn r3251<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::RowExpr(P::new(RowExpr {
        values: p.get::<Vec<Expr>>(b + 1)?,
        ..Default::default()
    })))
}

/// `PlanReplayerStmt: plan replayer dump PlanReplayerDumpOpt explain ExplainableStmt`
#[inline(always)]
fn r3252<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut x = P::new(PlanReplayerStmt {
        stmt: p.peek_opt::<Stmt>(b + 5)?.cloned(),
        analyze: false,
        load: false,
        file: Str::new(),
        where_: None,
        order_by: None,
        limit: None,
        ..Default::default()
    });
    if !p.is_nil(b + 3) {
        x.historical_stats_info = Some(p.get::<P<AsOfClause>>(b + 3)?);
    }
    let mut start_offset = p.start_offset(b + 5);
    let src = p.src_at(start_offset, p.src.len() as i64)?.trim();
    let text = p.text_of(src);
    if let Some(x) = nn!(x.stmt.as_mut()).text_mut() {
        *x = text;
    };
    Ok(Val::Stmt(Stmt::from(x)))
}

/// `PlanReplayerStmt: plan replayer dump PlanReplayerDumpOpt explain analyze ExplainableStmt`
#[inline(always)]
fn r3253<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut x = P::new(PlanReplayerStmt {
        stmt: p.peek_opt::<Stmt>(b + 6)?.cloned(),
        analyze: true,
        load: false,
        file: Str::new(),
        where_: None,
        order_by: None,
        limit: None,
        ..Default::default()
    });
    if !p.is_nil(b + 3) {
        x.historical_stats_info = Some(p.get::<P<AsOfClause>>(b + 3)?);
    }
    let mut start_offset = p.start_offset(b + 6);
    let src = p.src_at(start_offset, p.src.len() as i64)?.trim();
    let text = p.text_of(src);
    if let Some(x) = nn!(x.stmt.as_mut()).text_mut() {
        *x = text;
    };
    Ok(Val::Stmt(Stmt::from(x)))
}

/// `PlanReplayerStmt: plan replayer dump PlanReplayerDumpOpt explain slow query WhereClauseOptional OrderByOptional SelectStmtLimitOpt`
#[inline(always)]
fn r3254<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut x = P::new(PlanReplayerStmt {
        stmt: None,
        analyze: false,
        load: false,
        file: Str::new(),
        ..Default::default()
    });
    if !p.is_nil(b + 3) {
        x.historical_stats_info = Some(p.get::<P<AsOfClause>>(b + 3)?);
    }
    if !p.is_nil(b + 7) {
        x.where_ = Some(p.get::<Expr>(b + 7)?);
    }
    if !p.is_nil(b + 8) {
        x.order_by = Some(p.get::<P<OrderByClause>>(b + 8)?);
    }
    if !p.is_nil(b + 9) {
        x.limit = Some(p.get::<P<Limit>>(b + 9)?);
    }
    Ok(Val::Stmt(Stmt::from(x)))
}

/// `PlanReplayerStmt: plan replayer dump PlanReplayerDumpOpt explain analyze slow query WhereClauseOptional OrderByOptional SelectStmtLimitOpt`
#[inline(always)]
fn r3255<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut x = P::new(PlanReplayerStmt {
        stmt: None,
        analyze: true,
        load: false,
        file: Str::new(),
        ..Default::default()
    });
    if !p.is_nil(b + 3) {
        x.historical_stats_info = Some(p.get::<P<AsOfClause>>(b + 3)?);
    }
    if !p.is_nil(b + 8) {
        x.where_ = Some(p.get::<Expr>(b + 8)?);
    }
    if !p.is_nil(b + 9) {
        x.order_by = Some(p.get::<P<OrderByClause>>(b + 9)?);
    }
    if !p.is_nil(b + 10) {
        x.limit = Some(p.get::<P<Limit>>(b + 10)?);
    }
    Ok(Val::Stmt(Stmt::from(x)))
}

/// `PlanReplayerStmt: plan replayer dump PlanReplayerDumpOpt explain stringLit`
#[inline(always)]
fn r3256<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut x = P::new(PlanReplayerStmt {
        stmt: None,
        analyze: false,
        load: false,
        file: p.ident(b + 5)?,
        ..Default::default()
    });
    if !p.is_nil(b + 3) {
        x.historical_stats_info = Some(p.get::<P<AsOfClause>>(b + 3)?);
    }
    Ok(Val::Stmt(Stmt::from(x)))
}

/// `PlanReplayerStmt: plan replayer dump PlanReplayerDumpOpt explain analyze stringLit`
#[inline(always)]
fn r3257<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut x = P::new(PlanReplayerStmt {
        stmt: None,
        analyze: true,
        load: false,
        file: p.ident(b + 6)?,
        ..Default::default()
    });
    if !p.is_nil(b + 3) {
        x.historical_stats_info = Some(p.get::<P<AsOfClause>>(b + 3)?);
    }
    Ok(Val::Stmt(Stmt::from(x)))
}

/// `PlanReplayerStmt: plan replayer dump PlanReplayerDumpOpt explain '(' StringList ')'`
#[inline(always)]
fn r3258<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut x = P::new(PlanReplayerStmt {
        stmt: None,
        analyze: false,
        load: false,
        file: Str::new(),
        stmt_list: p.get::<Vec<Str>>(b + 6)?,
        ..Default::default()
    });
    if !p.is_nil(b + 3) {
        x.historical_stats_info = Some(p.get::<P<AsOfClause>>(b + 3)?);
    }
    Ok(Val::Stmt(Stmt::from(x)))
}

/// `PlanReplayerStmt: plan replayer dump PlanReplayerDumpOpt explain analyze '(' StringList ')'`
#[inline(always)]
fn r3259<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut x = P::new(PlanReplayerStmt {
        stmt: None,
        analyze: true,
        load: false,
        file: Str::new(),
        stmt_list: p.get::<Vec<Str>>(b + 7)?,
        ..Default::default()
    });
    if !p.is_nil(b + 3) {
        x.historical_stats_info = Some(p.get::<P<AsOfClause>>(b + 3)?);
    }
    Ok(Val::Stmt(Stmt::from(x)))
}

/// `PlanReplayerStmt: plan replayer load stringLit`
#[inline(always)]
fn r3260<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut x = P::new(PlanReplayerStmt {
        stmt: None,
        analyze: false,
        load: true,
        file: p.ident(b + 3)?,
        where_: None,
        order_by: None,
        limit: None,
        ..Default::default()
    });
    Ok(Val::Stmt(Stmt::from(x)))
}

/// `PlanReplayerStmt: plan replayer capture stringLit stringLit`
#[inline(always)]
fn r3261<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut x = P::new(PlanReplayerStmt {
        stmt: None,
        analyze: false,
        capture: true,
        sql_digest: p.ident(b + 3)?,
        plan_digest: p.ident(b + 4)?,
        where_: None,
        order_by: None,
        limit: None,
        ..Default::default()
    });
    Ok(Val::Stmt(Stmt::from(x)))
}

/// `PlanReplayerStmt: plan replayer capture remove stringLit stringLit`
#[inline(always)]
fn r3262<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut x = P::new(PlanReplayerStmt {
        stmt: None,
        analyze: false,
        remove: true,
        sql_digest: p.ident(b + 4)?,
        plan_digest: p.ident(b + 5)?,
        where_: None,
        order_by: None,
        limit: None,
        ..Default::default()
    });
    Ok(Val::Stmt(Stmt::from(x)))
}

/// `PlanReplayerDumpOpt: with stats AsOfClause`
#[inline(always)]
fn r3264<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::AsOfClause(p.get::<P<AsOfClause>>(b + 2)?))
}

/// `TrafficStmt: traffic capture to stringLit TrafficCaptureOptList`
#[inline(always)]
fn r3265<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut x = P::new(TrafficStmt {
        op_type: TrafficOpType::Capture,
        dir: p.ident(b + 3)?,
        ..Default::default()
    });
    if !p.is_nil(b + 4) {
        x.options = p.get::<Vec<TrafficOption>>(b + 4)?;
    }
    Ok(Val::Stmt(Stmt::from(x)))
}

/// `TrafficStmt: traffic replay from stringLit TrafficReplayOptList`
#[inline(always)]
fn r3266<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut x = P::new(TrafficStmt {
        op_type: TrafficOpType::Replay,
        dir: p.ident(b + 3)?,
        ..Default::default()
    });
    if !p.is_nil(b + 4) {
        x.options = p.get::<Vec<TrafficOption>>(b + 4)?;
    }
    Ok(Val::Stmt(Stmt::from(x)))
}

/// `TrafficStmt: show traffic jobs`
#[inline(always)]
fn r3267<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(TrafficStmt {
        op_type: TrafficOpType::Show,
        ..Default::default()
    }))))
}

/// `TrafficStmt: cancel traffic jobs`
#[inline(always)]
fn r3268<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(TrafficStmt {
        op_type: TrafficOpType::Cancel,
        ..Default::default()
    }))))
}

/// `TrafficCaptureOptList: TrafficCaptureOpt`
#[inline(always)]
fn r3269<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::TrafficOptionList(vec![
        p.get::<P<TrafficOption>>(b)?.into_inner(),
    ]))
}

/// `TrafficCaptureOptList: TrafficCaptureOptList TrafficCaptureOpt`
#[inline(always)]
fn r3270<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::TrafficOptionList(pushed(
        p.get::<Vec<TrafficOption>>(b)?,
        p.get::<P<TrafficOption>>(b + 1)?.into_inner(),
    )))
}

/// `TrafficCaptureOpt: timeDuration EqOpt stringLit`
#[inline(always)]
fn r3271<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let _ = match parse_go_duration(p.ident_ref(b + 2)?) {
        Ok(v) => v,
        Err(err) => {
            let e = p.errorf(
                "The DURATION option is not a valid duration: %s",
                &[Arg::S(bytes(&err.full()))],
            );
            p.append_error(e);
            return Err(Abort);
        }
    };
    Ok(Val::TrafficOption(P::new(TrafficOption {
        option_type: TrafficOptionType::Duration,
        str_value: p.ident(b + 2)?,
        ..Default::default()
    })))
}

/// `TrafficCaptureOpt: encryptionMethod EqOpt stringLit`
#[inline(always)]
fn r3272<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::TrafficOption(P::new(TrafficOption {
        option_type: TrafficOptionType::EncryptionMethod,
        str_value: p.ident(b + 2)?,
        ..Default::default()
    })))
}

/// `TrafficCaptureOpt: compress EqOpt Boolean`
#[inline(always)]
fn r3273<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::TrafficOption(P::new(TrafficOption {
        option_type: TrafficOptionType::Compress,
        bool_value: *p.peek::<bool>(b + 2)?,
        ..Default::default()
    })))
}

/// `TrafficReplayOpt: user EqOpt stringLit`
#[inline(always)]
fn r3276<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::TrafficOption(P::new(TrafficOption {
        option_type: TrafficOptionType::Username,
        str_value: p.ident(b + 2)?,
        ..Default::default()
    })))
}

/// `TrafficReplayOpt: password EqOpt stringLit`
#[inline(always)]
fn r3277<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::TrafficOption(P::new(TrafficOption {
        option_type: TrafficOptionType::Password,
        str_value: p.ident(b + 2)?,
        ..Default::default()
    })))
}

/// `TrafficReplayOpt: speed EqOpt NumLiteral`
#[inline(always)]
fn r3278<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut yy = Val::None;
    yy = Val::TrafficOption(P::new(TrafficOption {
        option_type: TrafficOptionType::Speed,
        float_value: Some({
            let v = p.take(b + 2);
            value_expr_with(v, "", "")?
        }),
        ..Default::default()
    }));
    Ok(yy)
}

/// `TrafficReplayOpt: readOnly EqOpt Boolean`
#[inline(always)]
fn r3279<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::TrafficOption(P::new(TrafficOption {
        option_type: TrafficOptionType::ReadOnly,
        bool_value: *p.peek::<bool>(b + 2)?,
        ..Default::default()
    })))
}

/// `OptSpPdparams: `
#[inline(always)]
fn r3280<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::StoreParameterList(Vec::new()))
}

/// `SpPdparams: SpPdparams ',' SpPdparam`
#[inline(always)]
fn r3282<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut l = p.get::<Vec<StoreParameter>>(b)?;
    l.push(p.get::<P<StoreParameter>>(b + 2)?.into_inner());
    Ok(Val::StoreParameterList(l))
}

/// `SpPdparams: SpPdparam`
#[inline(always)]
fn r3283<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::StoreParameterList(vec![
        p.get::<P<StoreParameter>>(b)?.into_inner(),
    ]))
}

/// `SpPdparam: SpOptInout Identifier Type`
#[inline(always)]
fn r3284<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut x = P::new(StoreParameter {
        paramstatus: *p.peek::<i64>(b)?,
        param_type: p.get::<P<FieldType>>(b + 2)?,
        param_name: p.ident(b + 1)?,
    });
    Ok(Val::StoreParameter(x))
}

/// `ProcedureDeclIdents: Identifier`
#[inline(always)]
fn r3309<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::StrList(vec![to_lower(p.ident_ref(b)?)]))
}

/// `ProcedureDeclIdents: ProcedureDeclIdents ',' Identifier`
#[inline(always)]
fn r3310<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut l = p.get::<Vec<Str>>(b)?;
    l.push(to_lower(p.ident_ref(b + 2)?));
    Ok(Val::StrList(l))
}

/// `ProcedureDecl: declare ProcedureDeclIdents Type ProcedureOptDefault`
#[inline(always)]
fn r3313<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut x = P::new(ProcedureDecl {
        decl_names: p.get::<Vec<Str>>(b + 1)?,
        decl_type: p.get::<P<FieldType>>(b + 2)?,
        procedure_decl_info: Default::default(),
        decl_default: Default::default(),
    });
    if !p.is_nil(b + 3) {
        x.decl_default = Some(p.get::<Expr>(b + 3)?);
    }
    Ok(Val::ProcedureDecl(x))
}

/// `ProcedureDecl: declare ProcedureIdentifier cursor forKwd ProcedureCursorSelectStmt`
#[inline(always)]
fn r3314<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut name = to_lower(p.ident_ref(b + 1)?);
    Ok(Val::ProcedureCursor(P::new(ProcedureCursor {
        cur_name: name,
        selectstring: p.get::<Stmt>(b + 4)?,
        procedure_decl_info: Default::default(),
    })))
}

/// `ProcedureDecl: declare ProcedureHandlerType handler forKwd ProcedureHcondList ProcedureProcStmt`
#[inline(always)]
fn r3315<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::ProcedureErrorControl(P::new(ProcedureErrorControl {
        control_handle: *p.peek::<i64>(b + 1)?,
        error_con: p.get::<Vec<ErrNode>>(b + 4)?,
        operate: p.get::<Stmt>(b + 5)?,
        procedure_decl_info: Default::default(),
    })))
}

/// `ProcedureHcondList: ProcedureHcond`
#[inline(always)]
fn r3318<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::ErrNodeList(vec![p.get::<ErrNode>(b)?]))
}

/// `ProcedureHcondList: ProcedureHcondList ',' ProcedureHcond`
#[inline(always)]
fn r3319<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut l = p.get::<Vec<ErrNode>>(b)?;
    l.push(p.get::<ErrNode>(b + 2)?);
    Ok(Val::ErrNodeList(l))
}

/// `ProcedureHcond: ProcedurceCond`
#[inline(always)]
fn r3320<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(p.get::<ErrNode>(b)?)))
}

/// `ProcedureHcond: sqlwarning`
#[inline(always)]
fn r3321<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(ProcedureErrorCon {
        error_con: 0,
        ..Default::default()
    }))))
}

/// `ProcedureHcond: not found`
#[inline(always)]
fn r3322<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(ProcedureErrorCon {
        error_con: 1,
        ..Default::default()
    }))))
}

/// `ProcedureHcond: sqlexception`
#[inline(always)]
fn r3323<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(ProcedureErrorCon {
        error_con: 2,
        ..Default::default()
    }))))
}

/// `ProcedurceCond: NUM`
#[inline(always)]
fn r3324<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(ProcedureErrorVal {
        error_num: get_uint64_from_num(p.raw(b)),
        ..Default::default()
    }))))
}

/// `ProcedurceCond: sqlstate optValue stringLit`
#[inline(always)]
fn r3325<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(ProcedureErrorState {
        code_status: p.ident(b + 2)?,
        ..Default::default()
    }))))
}

/// `ProcedureOpenCur: open ProcedureIdentifier`
#[inline(always)]
fn r3328<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut name = to_lower(p.ident_ref(b + 1)?);
    Ok(Val::Stmt(Stmt::from(P::new(ProcedureOpenCur {
        cur_name: name,
        ..Default::default()
    }))))
}

/// `ProcedureFetchInto: fetch ProcedureOptFetchNo ProcedureIdentifier into ProcedureFetchList`
#[inline(always)]
fn r3329<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut name = to_lower(p.ident_ref(b + 2)?);
    Ok(Val::Stmt(Stmt::from(P::new(ProcedureFetchInto {
        cur_name: name,
        variables: p.get::<Vec<Str>>(b + 4)?,
        ..Default::default()
    }))))
}

/// `ProcedureCloseCur: close ProcedureIdentifier`
#[inline(always)]
fn r3330<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut name = to_lower(p.ident_ref(b + 1)?);
    Ok(Val::Stmt(Stmt::from(P::new(ProcedureCloseCur {
        cur_name: name,
        ..Default::default()
    }))))
}

/// `ProcedureDeclsOpt: `
#[inline(always)]
fn r3336<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::DeclNodeList(Vec::new()))
}

/// `ProcedureDecls: ProcedureDecl ';'`
#[inline(always)]
fn r3338<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::DeclNodeList(vec![p.get::<DeclNode>(b)?]))
}

/// `ProcedureDecls: ProcedureDecls ProcedureDecl ';'`
#[inline(always)]
fn r3339<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut l = p.get::<Vec<DeclNode>>(b)?;
    l.push(p.get::<DeclNode>(b + 1)?);
    Ok(Val::DeclNodeList(l))
}

/// `ProcedureProcStmts: `
#[inline(always)]
fn r3340<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::StmtList(Vec::new()))
}

/// `ProcedureProcStmts: ProcedureProcStmts ProcedureProcStmt ';'`
#[inline(always)]
fn r3341<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut l = p.get::<Vec<Stmt>>(b)?;
    l.push(p.get::<Stmt>(b + 1)?);
    Ok(Val::StmtList(l))
}

/// `ProcedureProcStmt1s: ProcedureProcStmt ';'`
#[inline(always)]
fn r3342<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::StmtList(vec![p.get::<Stmt>(b)?]))
}

/// `ProcedureBlockContent: begin ProcedureDeclsOpt ProcedureProcStmts end`
#[inline(always)]
fn r3344<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut x = P::new(ProcedureBlock {
        procedure_vars: p.get::<Vec<DeclNode>>(b + 1)?,
        procedure_proc_stmts: p.get::<Vec<Stmt>>(b + 2)?,
        ..Default::default()
    });
    Ok(Val::Stmt(Stmt::from(x)))
}

/// `ProcedureIfstmt: ifKwd ProcedureIf end ifKwd`
#[inline(always)]
fn r3345<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(ProcedureIfInfo {
        if_body: p.get::<P<ProcedureIfBlock>>(b + 1)?,
        text: Text::default(),
    }))))
}

/// `ProcedureIf: Expression then ProcedureProcStmt1s procedurceElseIfs`
#[inline(always)]
fn r3346<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut if_block = P::new(ProcedureIfBlock {
        if_expr: p.get::<Expr>(b)?,
        procedure_if_stmts: p.get::<Vec<Stmt>>(b + 2)?,
        procedure_else_stmt: Default::default(),
        text: Text::default(),
    });
    if !p.is_nil(b + 3) {
        if_block.procedure_else_stmt = Some(p.get::<Stmt>(b + 3)?);
    }
    Ok(Val::Stmt(Stmt::from(if_block)))
}

/// `procedurceElseIfs: elseIfKwd ProcedureIf`
#[inline(always)]
fn r3348<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(ProcedureElseIfBlock {
        procedure_if_stmt: p.get::<P<ProcedureIfBlock>>(b + 1)?,
        text: Text::default(),
    }))))
}

/// `procedurceElseIfs: elseKwd ProcedureProcStmt1s`
#[inline(always)]
fn r3349<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(ProcedureElseBlock {
        procedure_if_stmts: p.get::<Vec<Stmt>>(b + 1)?,
        ..Default::default()
    }))))
}

/// `SimpleWhenThenList: SimpleWhenThen`
#[inline(always)]
fn r3352<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::SimpleWhenThenStmtList(vec![
        p.get::<P<SimpleWhenThenStmt>>(b)?.into_inner(),
    ]))
}

/// `SimpleWhenThenList: SimpleWhenThenList SimpleWhenThen`
#[inline(always)]
fn r3353<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut l = p.get::<Vec<SimpleWhenThenStmt>>(b)?;
    l.push(p.get::<P<SimpleWhenThenStmt>>(b + 1)?.into_inner());
    Ok(Val::SimpleWhenThenStmtList(l))
}

/// `SearchedWhenThenList: SearchWhenThen`
#[inline(always)]
fn r3354<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::SearchWhenThenStmtList(vec![
        p.get::<P<SearchWhenThenStmt>>(b)?.into_inner(),
    ]))
}

/// `SearchedWhenThenList: SearchedWhenThenList SearchWhenThen`
#[inline(always)]
fn r3355<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut l = p.get::<Vec<SearchWhenThenStmt>>(b)?;
    l.push(p.get::<P<SearchWhenThenStmt>>(b + 1)?.into_inner());
    Ok(Val::SearchWhenThenStmtList(l))
}

/// `SimpleWhenThen: when Expression then ProcedureProcStmt1s`
#[inline(always)]
fn r3356<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(SimpleWhenThenStmt {
        expr: p.get::<Expr>(b + 1)?,
        procedure_stmts: p.get::<Vec<Stmt>>(b + 3)?,
        text: Text::default(),
    }))))
}

/// `SearchWhenThen: when Expression then ProcedureProcStmt1s`
#[inline(always)]
fn r3357<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(SearchWhenThenStmt {
        expr: p.get::<Expr>(b + 1)?,
        procedure_stmts: p.get::<Vec<Stmt>>(b + 3)?,
        text: Text::default(),
    }))))
}

/// `ElseCaseOpt: elseKwd ProcedureProcStmt1s`
#[inline(always)]
fn r3359<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::StmtList(p.get::<Vec<Stmt>>(b + 1)?))
}

/// `ProcedureSimpleCase: caseKwd Expression SimpleWhenThenList ElseCaseOpt end caseKwd`
#[inline(always)]
fn r3360<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut case_stmt = P::new(SimpleCaseStmt {
        condition: p.get::<Expr>(b + 1)?,
        when_cases: p.get::<Vec<SimpleWhenThenStmt>>(b + 2)?,
        else_cases: Default::default(),
        text: Text::default(),
    });
    if !p.is_nil(b + 3) {
        case_stmt.else_cases = p.get::<Vec<Stmt>>(b + 3)?;
    }
    Ok(Val::Stmt(Stmt::from(case_stmt)))
}

/// `ProcedureSearchedCase: caseKwd SearchedWhenThenList ElseCaseOpt end caseKwd`
#[inline(always)]
fn r3361<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut case_stmt = P::new(SearchCaseStmt {
        when_cases: p.get::<Vec<SearchWhenThenStmt>>(b + 1)?,
        ..Default::default()
    });
    if !p.is_nil(b + 2) {
        case_stmt.else_cases = p.get::<Vec<Stmt>>(b + 2)?;
    }
    Ok(Val::Stmt(Stmt::from(case_stmt)))
}

/// `ProcedureUnlabelLoopStmt: while Expression do ProcedureProcStmt1s end while`
#[inline(always)]
fn r3363<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(ProcedureWhileStmt {
        condition: p.get::<Expr>(b + 1)?,
        body: p.get::<Vec<Stmt>>(b + 3)?,
        text: Text::default(),
    }))))
}

/// `ProcedureUnlabelLoopStmt: repeat ProcedureProcStmt1s until Expression end repeat`
#[inline(always)]
fn r3364<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(ProcedureRepeatStmt {
        body: p.get::<Vec<Stmt>>(b + 1)?,
        condition: p.get::<Expr>(b + 3)?,
        text: Text::default(),
    }))))
}

/// `ProcedureLabeledBlock: ProcedureIdentifier ':' ProcedureBlockContent ProcedurceLabelOpt`
#[inline(always)]
fn r3365<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut label_block = P::new(ProcedureLabelBlock {
        label_name: Str::new_from(p.ident_ref(b)?),
        block: p.get::<P<ProcedureBlock>>(b + 2)?,
        label_error: Default::default(),
        label_end: Default::default(),
        text: Text::default(),
    });
    if !p.ident_ref(b + 3)?.is_empty() && !same(p.ident_ref(b)?, p.ident_ref(b + 3)?) {
        label_block.label_error = true;
        label_block.label_end = p.ident(b + 3)?;
    }
    Ok(Val::Stmt(Stmt::from(label_block)))
}

/// `ProcedurelabeledLoopStmt: ProcedureIdentifier ':' ProcedureUnlabelLoopStmt ProcedurceLabelOpt`
#[inline(always)]
fn r3368<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut label_loop = P::new(ProcedureLabelLoop {
        label_name: Str::new_from(p.ident_ref(b)?),
        block: p.get::<Stmt>(b + 2)?,
        label_error: Default::default(),
        label_end: Default::default(),
        text: Text::default(),
    });
    if !p.ident_ref(b + 3)?.is_empty() && !same(p.ident_ref(b)?, p.ident_ref(b + 3)?) {
        label_loop.label_error = true;
        label_loop.label_end = p.ident(b + 3)?;
    }
    Ok(Val::Stmt(Stmt::from(label_loop)))
}

/// `ProcedureIterate: iterate ProcedureIdentifier`
#[inline(always)]
fn r3369<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(ProcedureJump {
        name: p.ident(b + 1)?,
        is_leave: false,
        ..Default::default()
    }))))
}

/// `ProcedureLeave: leave ProcedureIdentifier`
#[inline(always)]
fn r3370<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(ProcedureJump {
        name: p.ident(b + 1)?,
        is_leave: true,
        ..Default::default()
    }))))
}

/// `CreateProcedureStmt: create procedure IfNotExists TableName '(' OptSpPdparams ')' ProcedureProcStmt`
#[inline(always)]
fn r3383<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let mut body = p.get::<Stmt>(b + 7)?;
    let s = p.src_at(p.start_offset(b + 7), p.look as i64)?.trim();
    let text = p.text_of(s);
    if let Some(t) = body.text_mut() {
        *t = text;
    }
    let params = p.src_at(p.start_offset(b + 4), p.start_offset(b + 6))?;
    let params = params.strip_prefix(b"(").unwrap_or(params).trim();
    Ok(Val::Stmt(Stmt::from(P::new(ProcedureInfo {
        if_not_exists: p.get(b + 2)?,
        procedure_name: p.get(b + 3)?,
        procedure_param: p.get(b + 5)?,
        procedure_body: Some(body),
        procedure_param_str: Str::new_from(params),
        text: Text::default(),
    }))))
}

/// `DropProcedureStmt: drop procedure IfExists TableName`
#[inline(always)]
fn r3384<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(DropProcedureStmt {
        if_exists: *p.peek::<bool>(b + 2)?,
        procedure_name: p.get::<P<TableName>>(b + 3)?,
        text: Text::default(),
    }))))
}

/// `CalibrateResourceStmt: calibrate resource CalibrateOption`
#[inline(always)]
fn r3385<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(
        p.get::<P<CalibrateResourceStmt>>(b + 2)?,
    )))
}

/// `CalibrateOption: `
#[inline(always)]
fn r3386<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::CalibrateResourceStmt(P::new(
        CalibrateResourceStmt::default(),
    )))
}

/// `CalibrateOption: DynamicCalibrateOptionList`
#[inline(always)]
fn r3387<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::CalibrateResourceStmt(P::new(CalibrateResourceStmt {
        dynamic_calibrate_resource_option_list: p.get::<Vec<DynamicCalibrateResourceOption>>(b)?,
        ..Default::default()
    })))
}

/// `CalibrateOption: CalibrateResourceWorkloadOption`
#[inline(always)]
fn r3388<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::CalibrateResourceStmt(P::new(CalibrateResourceStmt {
        tp: *p.peek::<CalibrateResourceType>(b)?,
        ..Default::default()
    })))
}

/// `DynamicCalibrateOptionList: DynamicCalibrateResourceOption`
#[inline(always)]
fn r3389<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::DynamicCalibrateResourceOptionList(vec![
        p.get::<P<DynamicCalibrateResourceOption>>(b)?.into_inner(),
    ]))
}

/// `DynamicCalibrateOptionList: DynamicCalibrateOptionList DynamicCalibrateResourceOption`
#[inline(always)]
fn r3390<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    if nn!(item(&p.peek::<Vec<DynamicCalibrateResourceOption>>(b)?, 0)).tp
        == p.peek::<P<DynamicCalibrateResourceOption>>(b + 1)?.tp
        || (p.peek::<Vec<DynamicCalibrateResourceOption>>(b)?.len() > 1
            && nn!(item(&p.peek::<Vec<DynamicCalibrateResourceOption>>(b)?, 1)).tp
                == p.peek::<P<DynamicCalibrateResourceOption>>(b + 1)?.tp)
    {
        let e = p.errorf("Dupliated options specified", &[]);
        p.append_error(e);
        return Err(Abort);
    }
    Ok(Val::DynamicCalibrateResourceOptionList(pushed(
        p.get::<Vec<DynamicCalibrateResourceOption>>(b)?,
        p.get::<P<DynamicCalibrateResourceOption>>(b + 1)?
            .into_inner(),
    )))
}

/// `DynamicCalibrateOptionList: DynamicCalibrateOptionList ',' DynamicCalibrateResourceOption`
#[inline(always)]
fn r3391<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    if nn!(item(&p.peek::<Vec<DynamicCalibrateResourceOption>>(b)?, 0)).tp
        == p.peek::<P<DynamicCalibrateResourceOption>>(b + 2)?.tp
        || (p.peek::<Vec<DynamicCalibrateResourceOption>>(b)?.len() > 1
            && nn!(item(&p.peek::<Vec<DynamicCalibrateResourceOption>>(b)?, 1)).tp
                == p.peek::<P<DynamicCalibrateResourceOption>>(b + 2)?.tp)
    {
        let e = p.errorf("Dupliated options specified", &[]);
        p.append_error(e);
        return Err(Abort);
    }
    Ok(Val::DynamicCalibrateResourceOptionList(pushed(
        p.get::<Vec<DynamicCalibrateResourceOption>>(b)?,
        p.get::<P<DynamicCalibrateResourceOption>>(b + 2)?
            .into_inner(),
    )))
}

/// `DynamicCalibrateResourceOption: startTime EqOpt Expression`
#[inline(always)]
fn r3392<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::DynamicCalibrateResourceOption(P::new(
        DynamicCalibrateResourceOption {
            tp: DynamicCalibrateType::StartTime,
            ts: Some(p.get::<Expr>(b + 2)?),
            ..Default::default()
        },
    )))
}

/// `DynamicCalibrateResourceOption: endTime EqOpt Expression`
#[inline(always)]
fn r3393<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::DynamicCalibrateResourceOption(P::new(
        DynamicCalibrateResourceOption {
            tp: DynamicCalibrateType::EndTime,
            ts: Some(p.get::<Expr>(b + 2)?),
            ..Default::default()
        },
    )))
}

/// `DynamicCalibrateResourceOption: timeDuration EqOpt stringLit`
#[inline(always)]
fn r3394<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    let _ = match parse_duration(p.ident_ref(b + 2)?) {
        Ok(v) => v,
        Err(err) => {
            let e = p.errorf(
                "The DURATION option is not a valid duration: %s",
                &[Arg::S(bytes(&err.full()))],
            );
            p.append_error(e);
            return Err(Abort);
        }
    };
    Ok(Val::DynamicCalibrateResourceOption(P::new(
        DynamicCalibrateResourceOption {
            tp: DynamicCalibrateType::Duration,
            str_value: p.ident(b + 2)?,
            ..Default::default()
        },
    )))
}

/// `DynamicCalibrateResourceOption: timeDuration EqOpt interval Expression TimeUnit`
#[inline(always)]
fn r3395<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::DynamicCalibrateResourceOption(P::new(
        DynamicCalibrateResourceOption {
            tp: DynamicCalibrateType::Duration,
            ts: Some(p.get::<Expr>(b + 3)?),
            unit: *p.peek::<TimeUnitType>(b + 4)?,
            ..Default::default()
        },
    )))
}

/// `CalibrateResourceWorkloadOption: workload tpcc`
#[inline(always)]
fn r3396<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::CalibrateResourceType(CalibrateResourceType::TPCC))
}

/// `CalibrateResourceWorkloadOption: workload oltpReadWrite`
#[inline(always)]
fn r3397<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::CalibrateResourceType(
        CalibrateResourceType::OLTPREADWRITE,
    ))
}

/// `CalibrateResourceWorkloadOption: workload oltpReadOnly`
#[inline(always)]
fn r3398<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::CalibrateResourceType(
        CalibrateResourceType::OLTPREADONLY,
    ))
}

/// `CalibrateResourceWorkloadOption: workload oltpWriteOnly`
#[inline(always)]
fn r3399<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::CalibrateResourceType(
        CalibrateResourceType::OLTPWRITEONLY,
    ))
}

/// `CalibrateResourceWorkloadOption: workload tpch10`
#[inline(always)]
fn r3400<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::CalibrateResourceType(CalibrateResourceType::TPCH10))
}

/// `AddQueryWatchStmt: query watch add QueryWatchOptionList`
#[inline(always)]
fn r3401<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(AddQueryWatchStmt {
        query_watch_option_list: p.get::<Vec<QueryWatchOption>>(b + 3)?,
        ..Default::default()
    }))))
}

/// `QueryWatchOptionList: QueryWatchOption`
#[inline(always)]
fn r3402<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::QueryWatchOptionList(vec![
        p.get::<P<QueryWatchOption>>(b)?.into_inner(),
    ]))
}

/// `QueryWatchOptionList: QueryWatchOptionList QueryWatchOption`
#[inline(always)]
fn r3403<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    add_option::<QueryWatchOption>(
        p,
        b,
        b + 1,
        |a, n| a.tp == n.tp,
        "Dupliated options specified",
    )
}

/// `QueryWatchOptionList: QueryWatchOptionList ',' QueryWatchOption`
#[inline(always)]
fn r3404<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    add_option::<QueryWatchOption>(
        p,
        b,
        b + 2,
        |a, n| a.tp == n.tp,
        "Dupliated options specified",
    )
}

/// `QueryWatchOption: resource group ResourceGroupName`
#[inline(always)]
fn r3405<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::QueryWatchOption(P::new(QueryWatchOption {
        tp: QueryWatchOptionType::ResourceGroup,
        resource_group_option: Some(P::new(QueryWatchResourceGroupOption {
            group_name_str: p.ci(b + 2)?,
            ..Default::default()
        })),
        ..Default::default()
    })))
}

/// `QueryWatchOption: resource group UserVariable`
#[inline(always)]
fn r3406<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::QueryWatchOption(P::new(QueryWatchOption {
        tp: QueryWatchOptionType::ResourceGroup,
        resource_group_option: Some(P::new(QueryWatchResourceGroupOption {
            group_name_expr: Some(p.get::<Expr>(b + 2)?),
            ..Default::default()
        })),
        ..Default::default()
    })))
}

/// `QueryWatchOption: action EqOpt ResourceGroupRunawayActionOption`
#[inline(always)]
fn r3407<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::QueryWatchOption(P::new(QueryWatchOption {
        tp: QueryWatchOptionType::Action,
        action_option: Some(p.get::<P<ResourceGroupRunawayActionOption>>(b + 2)?),
        ..Default::default()
    })))
}

/// `QueryWatchOption: QueryWatchTextOption`
#[inline(always)]
fn r3408<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::QueryWatchOption(P::new(QueryWatchOption {
        tp: QueryWatchOptionType::Type,
        text_option: Some(p.get::<P<QueryWatchTextOption>>(b)?),
        ..Default::default()
    })))
}

/// `QueryWatchTextOption: sql digest SimpleExpr`
#[inline(always)]
fn r3409<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::QueryWatchTextOption(P::new(QueryWatchTextOption {
        type_: RunawayWatchType::Similar,
        pattern_expr: p.get::<Expr>(b + 2)?,
        type_specified: Default::default(),
    })))
}

/// `QueryWatchTextOption: plan digest SimpleExpr`
#[inline(always)]
fn r3410<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::QueryWatchTextOption(P::new(QueryWatchTextOption {
        type_: RunawayWatchType::Plan,
        pattern_expr: p.get::<Expr>(b + 2)?,
        type_specified: Default::default(),
    })))
}

/// `QueryWatchTextOption: sql textType ResourceGroupRunawayWatchOption to SimpleExpr`
#[inline(always)]
fn r3411<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::QueryWatchTextOption(P::new(QueryWatchTextOption {
        type_: *p.peek::<RunawayWatchType>(b + 2)?,
        pattern_expr: p.get::<Expr>(b + 4)?,
        type_specified: true,
    })))
}

/// `DropQueryWatchStmt: query watch remove NUM`
#[inline(always)]
fn r3412<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(DropQueryWatchStmt {
        int_value: *p.peek::<i64>(b + 3)?,
        ..Default::default()
    }))))
}

/// `DropQueryWatchStmt: query watch remove resource group ResourceGroupName`
#[inline(always)]
fn r3413<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(DropQueryWatchStmt {
        group_name_str: p.ci(b + 5)?,
        ..Default::default()
    }))))
}

/// `DropQueryWatchStmt: query watch remove resource group UserVariable`
#[inline(always)]
fn r3414<'a>(p: &mut Run<'a>, b: usize) -> Action<'a> {
    Ok(Val::Stmt(Stmt::from(P::new(DropQueryWatchStmt {
        group_name_expr: Some(p.get::<Expr>(b + 5)?),
        ..Default::default()
    }))))
}

/// The action of each rule.
pub(crate) static ACTIONS: [for<'a> fn(&mut Run<'a>, usize) -> Result<(), Abort>; 3415] = actions![
    pass, pass, r2, r3, r4, r5, r6, r7, r8, r9, r10, r11, r12, r13, r14, r15, r16, r17, r18, r19,
    r20, r21, r22, r23, r24, r25, r26, r27, r28, r29, r30, r31, r32, r33, r34, r35, r36, r37, r38,
    r37, r40, r41, r42, r43, r43, r45, r46, r47, r48, r48, r50, r51, r51, r53, r54, r55, r56, r57,
    r58, r59, r60, r61, r62, r63, r64, r65, r66, r67, r68, r69, r70, r71, r72, r73, r73, r73, r73,
    r77, r78, r79, r80, r81, r82, r83, r84, r85, r86, r87, r88, r89, r90, r91, r92, r93, r94, r95,
    r96, r97, r98, r99, r100, r101, r102, r103, r104, r105, r106, r107, r108, r109, r110, r111,
    r112, r113, r114, r115, r116, r117, r118, r119, r120, r121, r122, r123, r124, r125, r126, r127,
    r128, r129, r130, r131, r132, r133, r134, r135, r136, r137, r138, r139, r140, r141, r142, r143,
    r144, r145, r146, r147, r148, r148, r148, r151, r152, r153, r154, r155, r156, r157, r158, r159,
    r160, r161, r162, r163, r164, r165, r166, r9, pass, r169, pass, r169, r172, r173, r174, r175,
    r175, r177, r178, r179, r180, r181, r182, r183, r184, r169, r172, pass, pass, nothing, pass,
    nothing, pass, r193, r194, r195, r196, pass, r198, r199, r200, r201, r9, r9, r204, pass, r206,
    r207, r208, r209, r210, r211, r212, r213, r214, r215, r216, r217, r218, r219, r220, r221, r222,
    r223, r175, r225, r226, r227, r228, r229, r230, r231, r232, r233, r234, r235, r236, r237, r238,
    r239, r240, r241, r242, r243, r244, r245, r246, r247, r248, r249, r250, r251, r252, r253, r254,
    r255, r256, r257, r258, r259, r260, r261, r262, r263, r264, r265, r266, r267, r268, r269, r270,
    r271, r272, r273, r274, r272, r272, r272, r278, r278, r272, r272, r282, r278, r284, r285, r286,
    r287, r288, r289, r290, r291, r292, r293, pass, r295, r225, r200, r201, r299, pass, r301, r302,
    r303, r304, r299, r306, r307, r308, nothing, pass, nothing, pass, nothing, pass, pass, r316,
    r169, r172, r169, pass, r321, r322, r323, r324, r325, r326, r327, r328, r329, r329, r331, r332,
    r333, r334, r335, r336, r337, r338, r339, r340, r341, r342, r343, r344, r345, r346, r347, r348,
    r349, r350, pass, pass, pass, r354, r355, r356, nothing, pass, r172, r172, r169, r362, r363,
    r364, pass, r366, r367, r368, r369, r370, r371, r372, r373, r374, r375, r376, r377, r378, r379,
    r380, r381, r382, r383, r384, r385, r386, r387, r388, r389, r390, pass, pass, pass, pass, r395,
    r225, r397, r398, r399, r398, r399, r398, r399, pass, pass, pass, pass, pass, pass, pass, pass,
    pass, pass, r397, pass, r416, r416, r418, r419, r419, r397, pass, r423, r424, pass, pass, pass,
    pass, pass, pass, pass, pass, pass, r434, r435, r436, pass, pass, pass, r440, r441, r442, r443,
    r444, r445, r446, r447, r448, r449, r225, r451, r452, r453, r454, r455, r456, r457, r458, r93,
    r460, r461, r9, r463, r464, r465, r466, r467, r468, r469, r470, r471, r472, r473, pass, r475,
    r476, r477, r478, pass, pass, pass, pass, r483, r484, r485, r486, r487, r488, r489, pass, r491,
    r492, r493, r494, r9, r169, r172, nothing, pass, r9, r501, r172, r169, r504, r505, r506, r9,
    r508, r509, r510, r9, r512, pass, r514, r515, r516, r517, r518, r519, r520, r9, r522, r523,
    r524, r172, r169, r172, r169, r529, r530, r175, pass, r9, r534, r535, r536, r535, r538, r9,
    r540, r541, r542, r543, r544, r225, r546, r547, r548, r549, r550, r551, r552, r553, r554, r555,
    r556, r557, r558, r559, r560, r561, r562, r563, r564, r565, r566, r567, r568, r569, r570, r571,
    r572, r573, nothing, pass, r576, r577, r577, r577, r580, pass, pass, pass, r584, r225, r93,
    r587, r172, r169, r590, r590, r592, r593, r594, r93, r596, r596, r598, pass, r9, r601, r200,
    r201, r9, r605, r605, r607, r608, r609, r610, r233, r233, r613, r614, r615, r616, r617, r233,
    r37, r38, r621, r9, r233, r624, r625, r626, r627, r233, r233, r630, r631, r632, r633, r233,
    r635, r636, r9, r638, r639, r233, r641, r642, r643, r644, r645, r646, r647, r648, r649, r650,
    r651, r652, r233, r654, r655, r656, r657, r658, r659, r660, r661, r662, r663, r664, r665, r666,
    r667, r668, r172, r169, r671, r672, r673, r674, r675, r676, r677, pass, pass, r680, r680, pass,
    r683, r684, r685, r686, r687, r688, r689, r690, r691, r692, r693, r694, r695, r696, r697, r698,
    nothing, pass, pass, pass, pass, nothing, pass, r9, r707, r708, r709, r710, pass, pass, pass,
    r714, r715, r716, r717, r718, r719, r720, r721, r722, r723, r724, r725, r724, r725, r728, r728,
    r730, r731, r732, r733, r733, r732, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass,
    r746, r747, r748, r749, r750, r751, r752, r753, r754, r755, r756, r757, r758, r759, r760, r761,
    r762, r763, r764, r765, r766, r767, r768, r769, r770, r771, r772, r773, r774, r775, r776, r777,
    r778, r779, r780, r781, r782, r783, r784, r785, r786, r787, r788, r789, r790, r791, r792, r793,
    r793, r795, r796, r797, r798, r799, r800, r801, r802, r803, r804, r805, r806, r807, r808, r809,
    r810, r811, r812, r813, r814, r815, r816, r817, pass, r819, r172, r169, r822, r823, r824, r825,
    r826, r827, r828, r829, r830, r831, r832, r833, pass, r835, pass, r837, pass, r321, r321, r841,
    r842, r841, pass, pass, pass, pass, r848, r849, r848, r849, r848, r849, r854, pass, r854, pass,
    r858, r833, r860, r861, r862, pass, r864, r865, r866, r867, r868, r868, r870, r871, r169, r172,
    r169, r172, r169, r172, r169, r172, r169, r172, r169, r172, r172, r172, r169, r887, r888, r889,
    r890, r891, r892, r893, r894, pass, pass, pass, r898, r899, r900, r901, r902, r903, r904, r905,
    r175, pass, pass, r225, pass, r225, r912, r913, r172, r169, r916, r9, r918, r9, pass, r921,
    r172, r169, r172, r169, r172, r169, r928, r929, r9, r931, r932, r933, r934, r935, r936, r937,
    r938, r939, r940, r941, r942, r943, r944, r945, r946, r947, r225, r233, r950, r951, r952, r953,
    r954, r955, r956, r957, r958, r9, pass, r225, r225, r963, r964, r965, r966, r967, r968, r969,
    r970, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass,
    pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass,
    pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass,
    pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass,
    pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass,
    pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass,
    pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass,
    pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass,
    pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass,
    pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass,
    pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass,
    pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass,
    pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass,
    pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass,
    pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass,
    pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass,
    pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass,
    pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass,
    pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass,
    pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass,
    pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass,
    pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass,
    pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass,
    pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass,
    pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass,
    pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass,
    pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass,
    pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass,
    pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass,
    pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass,
    pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass,
    pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass,
    pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass,
    pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass,
    pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass,
    pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass,
    pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass,
    pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass,
    pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass,
    r1594, r1595, r1596, r1597, r1598, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass,
    pass, pass, r1611, nothing, pass, r1614, r1615, r1615, r1615, r1618, r1619, r1620, r1620,
    r1620, r1623, r1624, pass, pass, r1627, r1628, r225, r854, pass, r849, r848, pass, r835, r1636,
    r1637, r9, r1639, r1640, r9, r1642, r9, r225, r1645, r1646, r1647, r1648, r1649, r1649, r1649,
    pass, r1653, r1649, r1649, r1656, r1656, r1658, r1659, r1660, r1661, r1662, r1663, r1664,
    r1665, r1666, r1667, r172, r169, r172, r172, r169, r9, pass, r1675, r1676, r1677, r1678, r1679,
    r1680, r1681, r1682, r1683, r1684, r1685, r1686, r1687, r1686, r1689, pass, r1691, r1692,
    r1693, pass, r1695, r1696, pass, pass, pass, r1700, pass, pass, r1703, pass, pass, r1706,
    r1707, r1708, r1709, r1710, r1706, pass, r1713, r1714, r1715, r1716, r1717, r1718, r1719,
    r1720, r1721, r1722, r1723, r1724, r1725, r1726, r1727, r172, r169, pass, pass, r172, r169,
    r172, pass, r169, pass, pass, r169, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass,
    pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass,
    pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass,
    pass, pass, pass, pass, pass, pass, nothing, pass, pass, pass, pass, pass, pass, pass, pass,
    pass, pass, pass, pass, r399, r1802, r1803, r399, r398, r398, r1807, r1808, r1809, r1810,
    r1811, r1812, r1813, r1814, r1815, r1816, r1817, r399, r399, r1820, r1821, r1821, r1823, r1824,
    r1825, r1825, r1825, r1828, r1828, r1830, r1830, r1832, r1833, r1834, r1835, r1832, r1837,
    r1838, pass, r1828, r399, r1842, r1843, r1844, r1843, pass, pass, pass, pass, r1850, r1851,
    r1852, r1853, r1854, pass, r1856, r1857, r1858, r1859, r1860, r1859, r1860, r1859, r1860,
    r1865, r1860, r1859, r1868, r1869, r1856, r1859, r1860, r1856, r1859, r1860, r1856, r1856,
    r1878, r1856, r1880, r1856, r1859, r1860, r1884, r1885, r1886, r1887, r1888, r1889, r848, r849,
    r233, r1893, r399, r1895, r9, r9, r1898, pass, r1900, r1901, r1902, r1903, r1904, r1905, r1906,
    r1907, r1908, r1909, r1910, r1911, r1912, r1913, r1914, r1915, r1916, r1917, r1918, r1919,
    r1912, r1913, r1914, r1915, r1916, r1917, r1918, r1919, r9, pass, r1930, r1931, r1932, r9,
    r1934, r1935, r1936, r1937, r1938, r1939, r1940, r1941, r1942, r1943, r1944, r1945, r1946,
    r1947, r1948, r1949, r1950, r1951, r1952, r1953, pass, r1955, r1956, r1957, r1958, r1959,
    r1955, r1961, r1958, r1959, nothing, pass, r172, r169, r1968, r1969, r1970, r1971, r1972, r848,
    r849, r1975, pass, pass, r1978, r1979, r1980, r1981, r1982, r1983, r1984, r1982, r1984, r1983,
    r1984, r1989, r1990, r1991, r1992, r1993, r1994, r1995, r9, r1997, r1998, r1999, r2000, r2001,
    r2002, r2003, r2004, r2005, r9, r93, r2008, r2009, r2010, r2011, r2012, r2013, r2014, r225,
    r2016, r2017, r2018, r2019, pass, r9, r2022, r2023, r2024, r2025, r2026, r2027, r2028, r2029,
    pass, r9, r2032, r9, r1663, r9, r2036, r2037, r2038, r2039, r2040, pass, r2042, r2043, r2044,
    r2045, r2046, r2047, pass, r2049, r2050, r2051, r2052, r9, r2054, r2027, r2056, pass, r2058,
    r2058, r2058, r2058, r2058, r2063, r2064, r2064, r2066, r2066, r2068, r9, r2070, r2071, r9,
    r1934, r172, r172, r169, r172, r172, r169, r2080, r2081, r2082, pass, r93, pass, pass, r2087,
    r2088, r2089, r2090, r2091, r295, r93, r2029, pass, r2029, pass, r2026, r2099, r2100, r2101,
    r2102, r2103, r2104, r2105, r2106, r2107, r2108, r200, r201, r200, r201, r2113, r2114, r2115,
    pass, r2117, r2118, r2119, r2120, r2121, r2122, r2123, r2124, r2125, r2126, r2127, r2128,
    r2129, nothing, pass, pass, pass, pass, r9, r2136, r2137, r2138, pass, pass, pass, pass, r2143,
    pass, r2145, r2146, r2147, r2148, r9, pass, r2151, r2152, r2153, r2154, r2155, r2156, r2157,
    r2158, r2159, r2160, pass, r2162, pass, r2164, r9, pass, r169, r172, r2169, r9, pass, r9, pass,
    r2174, r2175, r2176, r2176, r2176, r2176, r9, r2181, r2182, r2183, r2184, r2185, r2186, r2187,
    r2188, r2189, r2190, pass, pass, r2193, r2193, r2195, r2196, r2197, r2198, r2199, r2200, r2201,
    r2202, pass, r2204, r2205, r2206, r2207, r2208, r2209, pass, r2211, r2212, r2213, r2214, r2215,
    r2216, r2217, r2218, r2219, r2220, r2221, r2222, r2223, r2224, r2225, r2226, r2227, r2228,
    pass, r2230, r2231, r2232, r2233, r2234, r2235, r2236, r2237, r2238, r2239, r2240, r2241,
    r2242, pass, pass, pass, pass, r2247, pass, r2247, r2250, r2251, r2252, r2253, r2254, r2254,
    r2256, r2257, r2258, r2258, r2260, r2261, r2262, r2263, r835, r2265, r2266, r2267, r2266,
    r2269, r2270, pass, pass, r2273, r2274, r2275, r2276, r2277, r594, r2279, r2280, pass, r93,
    pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, r2296, r2297,
    r2298, r233, r2298, r233, r2302, r2303, r2304, r2305, r2306, r2307, r2308, r2309, r2310, r2311,
    r2312, r2313, r2314, r2315, r2316, r2317, r2318, r2319, r2320, r2321, r2322, r2323, r2324,
    r2325, r2326, r2327, r2328, r2329, r2330, r2331, r2332, r2333, r2334, r2335, r2336, r2337,
    r2338, r2338, r2340, r2341, r2342, r2343, r2344, r2345, r2346, r2347, r2348, r2349, r2350,
    r2351, r2352, r2353, r2354, r2355, r2356, r2357, r2358, r2359, r2360, r2361, r2362, r2363,
    r2364, r2365, r2366, r2367, r2368, r2369, r2370, r2371, r2372, r2373, r2374, r2375, r2376,
    r2377, r2378, r2379, r2380, r2381, r2382, r2383, r2384, r2385, r2386, r2387, r2388, r2389,
    r2390, r2391, r2392, r2393, r2394, r9, pass, r2397, r2398, r842, r2400, r2401, r2402, r2403,
    r2404, r2405, r2406, r2407, r9, r2409, r9, r2411, pass, pass, pass, pass, pass, r2417, r2417,
    r2419, r2420, r2421, r2422, r2423, r2424, r2425, r2426, r2427, r2428, r2429, r2430, r2431,
    r2432, r2433, r2434, r2435, r2436, r2437, r2438, r2439, r2440, r2441, r2442, r2443, r2444,
    r2445, r2446, r2447, r2448, r2449, r2450, r2451, r2452, r2453, r2454, r2455, r2456, r2457,
    r2458, r2459, r2460, r2461, r2462, r2463, r2464, r2465, r2466, r9, r2468, r1934, r172, r169,
    r172, r169, r172, r172, r169, r172, r2478, r2479, r2480, r2478, r172, r169, r175, r225, r2486,
    pass, pass, r2489, r765, r766, r2492, r2493, r2494, r2495, r2496, r2497, r2498, r2499, r2500,
    r2501, r2502, r2503, r2504, r2505, r172, r169, r172, r169, r169, r2189, pass, r172, r169, pass,
    pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass,
    pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass,
    pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass,
    pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass,
    pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass,
    pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, r584, pass, pass, pass,
    pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass,
    pass, pass, pass, pass, pass, pass, pass, pass, r584, pass, pass, pass, pass, pass, pass, pass,
    pass, pass, pass, pass, pass, pass, pass, pass, r584, pass, pass, r2655, r2656, r2657, r2658,
    r2659, pass, pass, r2662, pass, pass, pass, pass, r2667, r2668, r2669, r2670, pass, r2672,
    r2673, r2674, r2675, r2676, r2677, r2678, r2679, r2680, r2681, r2682, r2683, r2684, r2685,
    r2686, r2687, r2688, r2689, r2690, r2691, r2692, r2693, r2694, r2695, r2696, r2697, r2698,
    r2699, r2700, r2701, r2702, r2703, r2704, r2705, r2706, r2707, r2708, r2709, r2710, r2711,
    r2712, r2713, r2714, r2715, r2716, r2717, r172, r169, pass, pass, r549, pass, r2724, r2725,
    r2726, pass, r2728, r2724, r2725, r2726, r549, pass, nothing, pass, r2736, r19, r2738, r2739,
    r2740, r2741, r2742, r2743, r20, r2745, r2746, r2747, r2748, r2749, r2750, r2751, pass, pass,
    pass, r2755, r2756, r2757, r2758, r2759, r2760, r2761, r2762, r2762, r2764, r2760, r2761,
    r2762, r2764, r2769, r2764, r2769, r2760, r2760, nothing, pass, pass, r2777, r2777, r2777,
    r2780, r2781, r2782, r2782, r2780, r2782, r2786, r2787, r2788, r2787, r2788, r2791, r2791,
    r2793, r2794, r2795, r2796, r2797, r2798, r2799, r2800, r2801, r2802, r1948, r1949, r2805,
    pass, r2807, r2808, r2809, r2810, r2811, r2812, r2813, r2813, pass, pass, pass, pass, pass,
    pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, r2834,
    r2835, r2836, r2837, r2836, r2834, r2835, r2836, r2837, pass, r2844, r2845, r2846, r2847,
    r2848, r2849, r2850, r2851, r2852, r2853, pass, r2855, r2856, r2857, r2858, r2859, r2860,
    r2861, pass, r2863, r172, r169, r2866, r2866, r2868, r2869, r2870, r2871, r175, r225, pass,
    pass, pass, r175, r225, r765, r766, r2881, r2882, r2882, r2884, r2885, pass, pass, pass, pass,
    pass, pass, r2892, r2893, r2894, r2895, r1934, r9, pass, r2899, r2900, r2901, r2902, r2903,
    r2904, r2905, r2906, r2907, r2908, r2909, r2910, r2911, r2909, r2913, r2914, r2910, r2911,
    r2917, r2918, r2919, r2920, r2921, r2922, r2923, r2924, r2925, r2926, r2927, pass, r2929,
    r2930, r2931, r225, r2933, r2934, r2935, r2936, r2937, r2938, r2939, r2940, r9, r2942, r2943,
    r9, r2945, r2946, r233, r2948, r2949, r2950, r2951, r2952, r2953, r2954, r2955, r2956, r2957,
    r2958, r2959, r2960, r2961, r2962, r2963, r2946, r233, r2948, r2949, r233, r9, r2917, r2971,
    r2918, r2973, r2974, pass, pass, r2977, r2978, r2910, r2911, pass, pass, pass, r584, pass,
    pass, pass, pass, r2989, r2990, r2991, r2992, r2993, r2994, r2995, r2996, r2997, r2998, r2999,
    r3000, r3001, r3002, r3003, r3004, r3005, r3006, r3007, r3008, r3009, r3010, r3011, r3012,
    r3013, r3014, r3015, r3016, r172, r169, r172, r172, r172, r172, r765, r3024, pass, pass, pass,
    pass, pass, pass, pass, pass, pass, pass, pass, r3036, r3037, r3038, r3039, r3039, r3041,
    r3042, r3043, r3044, r3045, r3046, r3047, r3048, r3048, r3050, r3051, r3052, r3053, r3054,
    r3055, r3056, r3057, r3058, r3059, r3060, r3061, r3062, r3063, r3064, r3065, r3066, r3067,
    r3068, r3069, r3070, r3071, r3072, r3073, r3074, r3075, r3076, r3077, r3078, r3079, r3080,
    r3081, r3082, r3083, r3084, r3085, r3086, r3087, r3088, r3089, r3090, r3091, r3092, r3093,
    r3094, r3095, r3096, r172, r169, r3099, r3100, r3101, r3102, r3099, r3104, r9, r1969, r3107,
    r3108, pass, pass, r3111, r3112, r3113, r3114, r3115, r3116, r3117, r3118, pass, r2977, r2977,
    r3122, r3123, r3099, r3125, r3099, r3125, r3128, r225, r3130, r270, r3132, r3133, r3134, r3135,
    r3136, r3137, r3138, r3139, r3140, r233, r233, r233, r3144, r3145, r3146, pass, pass, r3149,
    r3150, r3151, r3152, r3153, r3154, r3155, r3156, pass, pass, pass, pass, r321, r2400, r842,
    r3164, r3165, r3166, r3167, r3168, r3169, r3170, r172, r169, r3173, r3174, r3175, r3176, r3177,
    r3178, r3179, r3180, r3181, r3182, r9, r3184, r3185, r3186, r172, r169, r3189, r3190, r3191,
    r3192, r3193, r9, r93, r3196, pass, r3198, r3199, r3200, r3201, r3202, r3203, r3204, r3205,
    r3206, r3207, r3208, r3209, r3208, r3211, r3212, r3213, r3214, r3215, r3216, r3217, pass,
    r3219, r3220, r3221, r3221, r3223, r3223, r3225, r3226, r3226, r3228, r3229, r3229, r3231,
    r3232, r3232, r3234, r3235, r3235, pass, r225, r3239, r3240, r3241, r3219, r3220, pass, r3245,
    r3246, r3246, r3248, r3249, r3250, r3251, r3252, r3253, r3254, r3255, r3256, r3257, r3258,
    r3259, r3260, r3261, r3262, r9, r3264, r3265, r3266, r3267, r3268, r3269, r3270, r3271, r3272,
    r3273, r3269, r3270, r3276, r3277, r3278, r3279, r3280, r233, r3282, r3283, r3284, r321, r321,
    r842, r2400, pass, pass, r584, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass,
    pass, pass, pass, pass, r584, pass, r233, r3309, r3310, r9, r1934, r3313, r3314, r3315, r321,
    r842, r3318, r3319, r3320, r3321, r3322, r3323, r3324, r3325, nothing, pass, r3328, r3329,
    r3330, nothing, pass, pass, r3309, r3310, r3336, r233, r3338, r3339, r3340, r3341, r3342,
    r3341, r3344, r3345, r3346, r9, r3348, r3349, r233, r233, r3352, r3353, r3354, r3355, r3356,
    r3357, r9, r3359, r3360, r3361, r233, r3363, r3364, r3365, r175, r233, r3368, r3369, r3370,
    pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, pass, r3383, r3384, r3385,
    r3386, r3387, r3388, r3389, r3390, r3391, r3392, r3393, r3394, r3395, r3396, r3397, r3398,
    r3399, r3400, r3401, r3402, r3403, r3404, r3405, r3406, r3407, r3408, r3409, r3410, r3411,
    r3412, r3413, r3414,
];
