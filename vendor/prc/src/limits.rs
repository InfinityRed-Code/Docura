// -*- mode: rust; coding: utf-8-unix -*-

// SPDX-License-Identifier: MIT
//
// SPDX-FileCopyrightText: Copyright Kristóf Ralovich (C) 2025-2026.
// All rights reserved.

pub const MAX_NUM_STR_LEN: u32 = 1024 * 16;
pub const MAX_NUM_USERDATA_BITS: u32 = 8 * 1024 * 256;
pub const MAX_NUM_ARRAY_ELEMENTS: u32 = 1024 * 1024 * 22;
pub const MAX_NUM_SECTION_BYTES: u32 = 1024 * 1024 * 384;

#[macro_export]
macro_rules! io_check_limit {
    ($value:expr, $limit:expr) => {
        if $value > $limit {
            return Err(std::io::Error::other(format!(
                "Violated limit {} ({}) > {} ({})!",
                stringify!($value),
                $value,
                stringify!($limit),
                $limit
            )));
        }
    };
}

// --- Docura: memory budget for untrusted input -------------------------

thread_local! {
    static BUDGET: std::cell::Cell<usize> = const { std::cell::Cell::new(usize::MAX) };
}

/// Sets how many bytes the arrays parsed on this thread may take from now
/// on (`usize::MAX` = unlimited, the default).
pub fn set_memory_budget(bytes: usize) {
    BUDGET.with(|b| b.set(bytes));
}

/// What is left of the budget set with [`set_memory_budget`].
pub fn memory_budget_left() -> usize {
    BUDGET.with(|b| b.get())
}

/// Charges `bytes` to the budget of this thread.
pub fn charge_bytes(bytes: usize) -> std::io::Result<()> {
    BUDGET.with(|b| {
        let left = b.get();
        if left == usize::MAX {
            return Ok(());
        }
        if bytes > left {
            return Err(std::io::Error::other("memory budget for PRC data exceeded"));
        }
        b.set(left - bytes);
        Ok(())
    })
}

/// An empty vector for `n` elements announced by the file: charged to the
/// budget in full, allocated only up to a small capacity (the rest grows
/// as elements are really read).
pub fn budgeted_vec<T>(n: usize) -> std::io::Result<Vec<T>> {
    charge_bytes(n.saturating_mul(std::mem::size_of::<T>().max(1)))?;
    Ok(Vec::with_capacity(n.min(1024)))
}

/// Upper bound for one decompressed section.
pub const MAX_NUM_DECOMPRESSED_SECTION_BYTES: usize = 1 << 30;
