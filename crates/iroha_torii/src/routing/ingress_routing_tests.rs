use super::IngressRouting;
use iroha_core::queue::{RoutingDecision, RoutingPlan};
#[test]
fn strict_durable_routing_always_carries_its_plan() {
    let expected = RoutingDecision::default();
    let selected = IngressRouting::StrictDurable(RoutingPlan::single(expected)).dispatch(
        7_u8,
        |_| panic!("strict durable routing must not use state-derived routing"),
        |_, _| panic!("strict durable routing must not use an ordinary routing plan"),
        |value, plan| (value, plan.coordinator_route()),
    );
    assert_eq!(selected, (7, expected));
}
