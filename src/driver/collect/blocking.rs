use korsai::wire::{CrateFacts, RawBlockingCall};

use crate::blocking;
use crate::walk::{Call, Collector, Cx};

/// Calls that block the thread, outside test code and off-executor offloads.
#[derive(Default)]
pub struct BlockingCalls {
    calls: Vec<RawBlockingCall>,
}

impl<'tcx> Collector<'tcx> for BlockingCalls {
    fn call(&mut self, cx: &mut Cx<'_, 'tcx>, call: &Call<'tcx>) {
        let scope = cx.scope;
        if scope.test
            || scope.in_offload
            || cx.keys.is_workspace_def(call.def_id)
            || cx.sites.written_by_another_package(call.span)
        {
            return;
        }
        let Some(name) = blocking::blocking_call(cx.tcx, call.def_id)
            .map(str::to_owned)
            .or_else(|| {
                call.receiver
                    .and_then(|ty| blocking::blocking_file_io(cx.tcx, call.def_id, ty))
            })
        else {
            return;
        };
        // From the callee to the closing parenthesis.
        let Some(site) = cx.position(call.span.to(call.expr.span)) else {
            return;
        };
        self.calls.push(RawBlockingCall {
            file: site.file,
            line: site.line,
            column: site.column,
            end: site.end,
            module: scope.module(),
            holder: scope.holder(),
            call: name,
            in_async: scope.in_async,
            in_test: scope.test,
            cfg_features: scope.cfg_features.clone(),
        });
    }

    fn finish(self: Box<Self>, facts: &mut CrateFacts) {
        facts.blocking_calls = self.calls;
    }
}
