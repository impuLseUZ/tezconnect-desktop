//! Lock helpers that turn lock poisoning into an [`AppError`] instead of panicking.

use std::sync::{Mutex, MutexGuard, RwLock, RwLockReadGuard, RwLockWriteGuard};

use crate::error::{AppError, AppResult};

pub fn lock<T>(m: &Mutex<T>) -> AppResult<MutexGuard<'_, T>> {
    m.lock()
        .map_err(|_| AppError::Internal("state lock poisoned".into()))
}

pub fn read<T>(l: &RwLock<T>) -> AppResult<RwLockReadGuard<'_, T>> {
    l.read()
        .map_err(|_| AppError::Internal("state lock poisoned".into()))
}

pub fn write<T>(l: &RwLock<T>) -> AppResult<RwLockWriteGuard<'_, T>> {
    l.write()
        .map_err(|_| AppError::Internal("state lock poisoned".into()))
}
