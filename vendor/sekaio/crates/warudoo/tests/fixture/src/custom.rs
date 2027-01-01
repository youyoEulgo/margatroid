mod nested {
    /// Not installed by any composition root.
    #[ecs::system(on(crate::Unused), emits(crate::Unused))]
    fn dormant(_: &mut ecs::World) {}
}
