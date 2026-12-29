#[cfg(feature = "ids_projection")]
#[tokio::test]
async fn iter_dispatch_triggers_ids_only_projection() {
    use iroha_data_model::{
        events::time::{ExecutionTime, TimeEventFilter},
        query::{
            self, QueryBox, QueryWithFilter, QueryWithParams,
            dsl::{CompoundPredicate, SelectorTuple},
        },
    };

    let domain = test_domain("w");
    let account = Account::new(ALICE_ID.clone()).build(&ALICE_ID);
    let mut world = World::with([domain], [account], []);
    // Add 2 time triggers
    {
        let mut block = world.triggers.block();
        let mut tx = block.transaction();
        let action = Action::new(
            [Log::new(iroha_logger::Level::INFO, "x".into())],
            Repeats::Indefinitely,
            ALICE_ID.clone(),
            TimeEventFilter::new(ExecutionTime::PreCommit),
        );
        let t1 = Trigger::new("t1".parse().unwrap(), action.clone())
            .try_into()
            .unwrap();
        let t2 = Trigger::new("t2".parse().unwrap(), action)
            .try_into()
            .unwrap();
        tx.add_time_trigger(t1).unwrap();
        tx.add_time_trigger(t2).unwrap();
        tx.apply();
        block.commit();
    }

    let kura = Kura::blank_kura_for_testing();
    let query_handle = LiveQueryStore::start_test();
    let state = State::new(world, kura, query_handle.clone());
    let qwf: QueryWithFilter<_> = QueryWithFilter::new(
        {
            #[cfg(not(feature = "fast_dsl"))]
            {
                Box::new(query::trigger::prelude::FindTriggers)
            }
            #[cfg(feature = "fast_dsl")]
            {
                ()
            }
        },
        CompoundPredicate::PASS,
        SelectorTuple::<Trigger>::ids_only(),
    );
    let qbox: QueryBox<query::QueryOutputBatchBox> = qwf.into();
    let qwp = QueryWithParams::new(qbox, query::parameters::QueryParams::default());
    let first = execute_iterable_request(QueryRequest::Start(qwp), &state, &query_handle).unwrap();
    let (batch, _rem, _cur) = first.into_parts();
    let ids = match batch.into_iter().next().expect("slice") {
        query::QueryOutputBatchBox::TriggerId(v) => v,
        other => panic!("unexpected batch variant: {other:?}"),
    };
    assert_eq!(ids.len(), 2);
    assert!(ids.iter().any(|id| id == &"t1".parse().unwrap()));
    assert!(ids.iter().any(|id| id == &"t2".parse().unwrap()));
}
