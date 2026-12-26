use mcl_core::{Effect, Expression, Reference};
use rusqlite::Connection;
use serde_json::json;
use storage_core::PageStore;

#[tokio::test]
async fn compress_reuses_retained_pages_and_only_persists_the_summary_once() {
    let dir = tempfile::tempdir().unwrap();
    let db = |name: &str| Connection::open(dir.path().join(name)).unwrap();
    let store = PageStore::create(db("state.sqlite"), db("@.sqlite")).unwrap();
    for block in ["history", "recent", "compact", "compact_saved"] {
        store.create_block(block).unwrap();
    }
    let evaluate = |source| {
        let expr = Expression::parse(source).unwrap();
        let mut sources = std::collections::BTreeSet::new();
        expr.eval_with(|key| {
            assert!(sources.insert(key.clone()));
            let Reference::Block(name) = key else {
                panic!()
            };
            Ok(store.read(name).unwrap())
        })
        .unwrap()
    };
    let original = store
        .save(
            &serde_json::from_value(json!([
                {"type":"user","content":"first"}, {"type":"assistant","content":"one"},
                {"type":"user","content":"second"}, {"type":"assistant","content":"two"}
            ]))
            .unwrap(),
        )
        .unwrap();
    store.append("recent", &original).unwrap();
    let context = "compact + compact_saved + recent";
    let display = "history + compact + recent";
    for round in 1..=2 {
        let before = evaluate(context);
        let visible = evaluate(display);
        let retained = before.slice(Some(-2), None);
        let effect = Effect::new("inference", Default::default()).unwrap();
        // Controlled inference boundary: materialize just the prefix, save the new output.
        let pool = &store;
        let prefix_len = before.len() - 2;
        let summary = effect
            .run(before.slice(None, Some(-2)), |_, prefix| async move {
                let input = pool.materialize(&prefix)?;
                assert_eq!(input.len(), prefix_len);
                pool.save(
                    &serde_json::from_value(
                        json!([{"type":"assistant","content":format!("summary {round}")}]),
                    )
                    .unwrap(),
                )
            })
            .await
            .unwrap();
        store
            .copy_index(&mut db(&format!("before_{round}.sqlite")))
            .unwrap();
        store.set("compact_saved", &retained).unwrap();
        store
            .append("history", &evaluate("compact + recent"))
            .unwrap();
        store.set("compact", &summary).unwrap();
        store
            .set("recent", &original.slice(Some(0), Some(0)))
            .unwrap();
        assert_eq!(evaluate(context), summary.concat(&retained));
        assert_eq!(evaluate(display), visible.concat(&summary));
        assert_eq!(
            evaluate("compact_saved[len-1] + compact_saved[len-1]"),
            retained
                .index(-1)
                .unwrap()
                .concat(&retained.index(-1).unwrap())
        );
        let saved =
            PageStore::open(db("state.sqlite"), db(&format!("before_{round}.sqlite"))).unwrap();
        assert_eq!(
            saved.read("recent").unwrap().len(),
            if round == 1 { 4 } else { 1 }
        );
        if round == 1 {
            let next = store
                .save(&serde_json::from_value(json!([{"type":"user","content":"third"}])).unwrap())
                .unwrap();
            store.append("recent", &next).unwrap();
        }
    }
    assert_eq!(
        db("state.sqlite")
            .query_row("SELECT count(*) FROM pages", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        7
    );
}
