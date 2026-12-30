use execution_core::{Expression, Reference};
#[test]
fn commands_are_not_expressions() {
    for source in [
        "CONFIG GET",
        "EFFECT ready",
        "INJECT ? TO messages",
        "CREATE BLOCK messages",
        "IMPORT TOOL tool:org/x:v1 AS x",
        "session.conversation",
        "inference(ctx)",
        "ctx = sys",
        "ctx; extra",
    ] {
        assert!(Expression::parse(source).is_err(), "{source}");
    }
}
#[test]
fn resource_and_block_references_are_distinct() {
    let ctx = Expression::parse("@message:org/sys:v1 + sys + sys[len-1]").unwrap();
    assert_eq!(
        ctx.references(),
        vec![
            Reference::Block("sys".into()),
            Reference::Resource("message:org/sys:v1".into())
        ]
    );
}
