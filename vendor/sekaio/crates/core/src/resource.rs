use std::any::{Any, TypeId};
use std::collections::HashMap;

pub trait Resource: Send + Sync + 'static {
    #[cfg(feature = "inspector")]
    #[doc(hidden)]
    fn __sekaio_fields(&self) -> crate::Fields {
        Vec::new()
    }
}

#[cfg(feature = "inspector")]
type ResourceView = fn(&dyn Any, &crate::Renderers) -> crate::ValueInfo;

pub(crate) struct ResourceRegistry {
    #[cfg(feature = "inspector")]
    views: HashMap<TypeId, ResourceView>,
    resources: HashMap<TypeId, Box<dyn Any + Send + Sync>>,
}

impl ResourceRegistry {
    pub(crate) fn new() -> Self {
        Self {
            resources: HashMap::new(),
            #[cfg(feature = "inspector")]
            views: HashMap::new(),
        }
    }

    pub(crate) fn insert<R: Resource>(&mut self, resource: R) {
        #[cfg(feature = "inspector")]
        self.views.insert(TypeId::of::<R>(), |v, r| {
            r.value(v.downcast_ref::<R>().unwrap(), R::__sekaio_fields)
        });
        self.resources.insert(TypeId::of::<R>(), Box::new(resource));
    }

    #[cfg(feature = "inspector")]
    pub(crate) fn inspect(&self, r: &crate::Renderers) -> Vec<crate::ValueInfo> {
        let mut items: Vec<_> = self
            .resources
            .iter()
            .map(|(id, v)| self.views[id](v.as_ref(), r))
            .collect();
        items.sort_by_key(|v| v.name);
        items
    }
    pub(crate) fn get<R: Resource>(&self) -> Option<&R> {
        self.resources.get(&TypeId::of::<R>())?.downcast_ref()
    }

    pub(crate) fn get_mut<R: Resource>(&mut self) -> Option<&mut R> {
        self.resources.get_mut(&TypeId::of::<R>())?.downcast_mut()
    }

    pub(crate) fn remove<R: Resource>(&mut self) -> Option<R> {
        self.resources
            .remove(&TypeId::of::<R>())?
            .downcast::<R>()
            .ok()
            .map(|resource| *resource)
    }

    pub(crate) fn contains<R: Resource>(&self) -> bool {
        self.resources.contains_key(&TypeId::of::<R>())
    }
}
