use std::future::Future;
use std::ops::Deref;

pub struct TaskPool;

impl TaskPool {
    pub fn spawn<T>(&self, future: impl Future<Output = T> + Send + 'static) -> Option<T> {
        drop(future);
        None
    }
}

pub struct IoTaskPool(TaskPool);

impl IoTaskPool {
    pub fn get() -> &'static IoTaskPool {
        &IoTaskPool(TaskPool)
    }
}

impl Deref for IoTaskPool {
    type Target = TaskPool;
    fn deref(&self) -> &TaskPool {
        &self.0
    }
}

pub struct ComputeTaskPool(TaskPool);

impl ComputeTaskPool {
    pub fn get() -> &'static ComputeTaskPool {
        &ComputeTaskPool(TaskPool)
    }
}

impl Deref for ComputeTaskPool {
    type Target = TaskPool;
    fn deref(&self) -> &TaskPool {
        &self.0
    }
}
