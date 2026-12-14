//! The item listing of the board has a bound of 100 pages (10000 items). A listing within the
//! bound is read over all its pages; a longer one is an error with a clear text and exit 3,
//! never a cut list.

use crate::support::board::FakeBoard;
use crate::support::cli::{crew, no_unhandled, run_ok};

/// The requests for a page of the item listing since request `from`.
fn listing_reads(fake: &FakeBoard, from: usize) -> usize {
    fake.requests()[from..]
        .iter()
        .filter(|r| r.path == "/graphql" && r.body.contains("items(first:100"))
        .count()
}

#[test]
fn status_reads_an_item_listing_of_many_pages() {
    let (fake, c, _b) = crew();
    fake.seed_inert_items(150);
    // 2 items per page: more than 75 pages, fewer than 100
    fake.page_item_list(2);
    let from = fake.requests().len();
    run_ok(&fake, &c, &["status"]);
    let reads = listing_reads(&fake, from);
    assert!((76..=100).contains(&reads), "{reads} listing reads");
    no_unhandled(&fake);
}

#[test]
fn status_on_a_board_past_the_bound_of_the_item_listing_ends_with_list_too_long_and_exit_3() {
    let (fake, c, _b) = crew();
    // 1 item per page: the bound of 100 pages is 100 items, and the crew has items too
    fake.seed_inert_items(100);
    fake.page_item_list(1);
    let from = fake.requests().len();
    let o = fake.run(&c.dir, &["status"]);
    assert_eq!(o.code, 3, "{}", o.all());
    assert!(o.stdout.is_empty(), "{}", o.all());
    assert!(
        o.stderr.contains(
            "list too long: items of the board: more than 100 pages (10000 items), and one item listing stops there. The listing leaves out archived items: on the board, archive the items of tickets that ended (merged or closed), then run the command again"
        ),
        "{}",
        o.all()
    );
    // the read stops at the bound
    assert_eq!(listing_reads(&fake, from), 100);
}
