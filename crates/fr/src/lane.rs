//! The kernel lane (内核 lane): the sanctioned carrier for blocking kernel
//! interaction on a current-thread runtime host.
//!
//! A current-thread runtime's driver (timers, spawned tasks) lives on its
//! single thread; a blocking kernel drive on that thread starves the
//! driver and deadlocks the tree (the dougong `runtime_starvation`
//! contract refuses it). Every kernel interaction — activation, setup,
//! the pump relay, shutdown — therefore runs on dedicated lane threads:
//! each lane parks only itself, while the runtime thread's own park loop
//! keeps the driver alive, so the waits a lane future registers are always
//! serviced. The lane marks itself through
//! `dougong_dylib::enter_kernel_lane` (the kernel's sanctioned-carrier
//! contract).

use std::sync::Arc;
use std::task::{Context as TaskContext, Poll};

/// The lane's park waker: unparks the driving thread on any registered
/// wakeup.
struct ThreadWaker(std::thread::Thread);

impl std::task::Wake for ThreadWaker {
    fn wake(self: Arc<Self>) {
        self.0.unpark();
    }
    fn wake_by_ref(self: &Arc<Self>) {
        self.0.unpark();
    }
}

/// Drives `future` to completion on the calling lane thread with the
/// runtime context entered. The caller must have marked the thread with
/// `dougong_dylib::enter_kernel_lane`.
pub fn drive_on_lane<T>(rt: &tokio::runtime::Handle, future: impl Future<Output = T>) -> T {
    let _runtime = rt.enter();
    let waker = std::task::Waker::from(Arc::new(ThreadWaker(std::thread::current())));
    let mut context = TaskContext::from_waker(&waker);
    let mut future = std::pin::pin!(future);
    loop {
        match future.as_mut().poll(&mut context) {
            Poll::Ready(output) => return output,
            Poll::Pending => std::thread::park(),
        }
    }
}
