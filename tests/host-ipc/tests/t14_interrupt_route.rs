// SPDX-License-Identifier: GPL-2.0-only
// INVARIANT I-IRQ (CLAUDE.md 12.2; MISCIS-Lean `Irq.lean`, `JoinIrq.lean`): an interrupt reaches the driver that
// registered its vector, as one message on that driver's endpoint, and nobody else; its line is masked on delivery
// and opened only by registration (or the driver's IrqUnmask); a driver's death masks its lines and ends its routes;
// and the EOI is sent on every path. A notice the queue has no room for is owed and sent later, never lost.
//
// The real kernel/src/interrupt/route.rs against the real routing.rs. The interrupt controller and the scheduler
// are recording stubs (src/lib.rs): they show what the kernel asked for, and decide nothing.
//
// One test, the scenarios in sequence: the owed-notice bits and `retry_missed` are process-wide, so two scenarios
// run on parallel threads would pay each other's debts (run that way, this failed 12 times in 30).
use host_ipc::*;
use host_ipc::arch::imp::{interrupts::eois, ioapic::is_masked};
use host_ipc::interrupt::route;
use host_ipc::ipc::{routing, queue::QUEUE_DEPTH};
use host_ipc::task::scheduler::woken;

fn t14a_a_registered_vector_reaches_its_driver_and_only_it() {
    let drv = ep(500); let other = ep(501);
    routing::register(drv, 0, g(1));
    routing::register(other, 0, g(1));
    assert!(is_masked(0x40), "a line starts masked");
    route::register(0x40, drv);
    assert!(!is_masked(0x40), "registration opens the line");
    let before = eois();
    take_irq(0x40);
    assert!(is_masked(0x40), "delivery masks the line until the driver unmasks it");
    assert_eq!(eois(), before + 1, "the EOI is sent");
    assert_eq!(drain_tags(drv, g(1)), vec![0x40], "one interrupt event, carrying the vector, on the driver's endpoint");
    assert!(drain_tags(other, g(1)).is_empty(), "nobody else hears it");
    assert_eq!(route::registered_endpoint(0x40), Some(drv));
}

fn t14b_an_unrouted_vector_is_discarded_masked_with_its_eoi() {
    let before = eois();
    take_irq(0x41);
    assert!(is_masked(0x41));
    assert_eq!(eois(), before + 1, "the EOI is sent even on discard");
    assert_eq!(route::registered_endpoint(0x41), None);
}

fn t14c_a_blocked_driver_is_woken() {
    let drv = ep(502);
    routing::register(drv, 0, g(1));
    route::register(0x42, drv);
    // The driver blocks in recv on its empty endpoint, as task slot 33.
    assert!(host_ipc::by_value::dequeue(drv, g(1), Some(33)).is_err());
    take_irq(0x42);
    assert!(woken().contains(&33), "the driver blocked on its endpoint is woken for the interrupt");
}

fn t14d_a_notice_with_no_room_is_owed_and_paid_on_the_tick() {
    let drv = ep(503);
    routing::register(drv, 0, g(1));
    route::register(0x43, drv);
    // Half the queue is the reserve: at half depth the notice is skipped, not queued.
    for i in 0..QUEUE_DEPTH / 2 { host_ipc::by_value::enqueue(drv, msg(i as u8, 300), g(1), None).unwrap(); }
    take_irq(0x43);
    assert_eq!(routing::endpoint_queue_depth(drv) as usize, QUEUE_DEPTH / 2, "skipped under pressure");
    // The tick, while the queue is still at the reserve: still owed, not dropped.
    route::retry_missed();
    assert_eq!(routing::endpoint_queue_depth(drv) as usize, QUEUE_DEPTH / 2);
    // The driver drains its queue; the next tick pays the debt.
    let _ = drain_tags(drv, g(1));
    route::retry_missed();
    assert_eq!(drain_tags(drv, g(1)), vec![0x43], "the owed notice is sent once there is room");
    route::retry_missed();
    assert!(drain_tags(drv, g(1)).is_empty(), "and only once");
}

fn t14e_a_dead_driver_s_lines_are_masked_and_its_routes_end() {
    let drv = ep(504); let heir = ep(505);
    routing::register(drv, 0, g(1));
    route::register(0x44, drv);
    route::register(0x45, drv);
    assert_eq!(route::unregister_endpoint(drv), 2, "both routes are ended");
    assert!(is_masked(0x44) && is_masked(0x45), "and both lines masked");
    take_irq(0x44);
    assert!(drain_tags(drv, g(1)).is_empty(), "the dead driver hears nothing more");
    // Its successor registers the vector and is the only one to hear it.
    routing::register(heir, 0, g(2));
    route::register(0x44, heir);
    take_irq(0x44);
    assert_eq!(drain_tags(heir, g(2)), vec![0x44]);
}

fn t14f_an_owed_notice_whose_route_died_is_dropped() {
    let drv = ep(506);
    routing::register(drv, 0, g(1));
    route::register(0x46, drv);
    for i in 0..QUEUE_DEPTH / 2 { host_ipc::by_value::enqueue(drv, msg(i as u8, 300), g(1), None).unwrap(); }
    take_irq(0x46);
    route::unregister_endpoint(drv);
    let _ = drain_tags(drv, g(1));
    route::retry_missed();
    assert!(drain_tags(drv, g(1)).is_empty(), "the notice is not sent to an endpoint that no longer holds the route");
}

#[test]
fn t14_interrupt_routing() {
    t14a_a_registered_vector_reaches_its_driver_and_only_it();
    t14b_an_unrouted_vector_is_discarded_masked_with_its_eoi();
    t14c_a_blocked_driver_is_woken();
    t14d_a_notice_with_no_room_is_owed_and_paid_on_the_tick();
    t14e_a_dead_driver_s_lines_are_masked_and_its_routes_end();
    t14f_an_owed_notice_whose_route_died_is_dropped();
}
