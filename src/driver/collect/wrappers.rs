use korsai::wire::{CrateFacts, RawAccessor, RawForwarder};

use crate::body;
use crate::walk::{Collector, Cx, FnOwner, Function};

/// Free functions and inherent methods that only forward to another function or hand out
/// fields of `self`.
#[derive(Default)]
pub struct WrapperFns {
    forwarders: Vec<RawForwarder>,
    accessors: Vec<RawAccessor>,
}

impl<'tcx> Collector<'tcx> for WrapperFns {
    fn function(&mut self, cx: &mut Cx<'_, 'tcx>, function: &Function<'_, 'tcx>) {
        let Some(key) = function.key else {
            return;
        };
        let parent = match function.owner {
            FnOwner::Free => None,
            FnOwner::Impl { trait_impl: false } => {
                cx.keys.parent_of_def(function.def_id.to_def_id())
            }
            FnOwner::Impl { trait_impl: true } | FnOwner::Trait => return,
        };
        let found = body::wrappers(
            cx.tcx,
            cx.keys,
            function.def_id,
            function.decl,
            function.body,
            key,
            parent.as_ref(),
        );
        self.forwarders.extend(found.forwarder);
        self.accessors.extend(found.accessor);
    }

    fn finish(self: Box<Self>, facts: &mut CrateFacts) {
        facts.forwarders = self.forwarders;
        facts.accessors = self.accessors;
    }
}
