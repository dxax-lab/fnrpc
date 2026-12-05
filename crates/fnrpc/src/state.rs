//! Compile-time-extracted application state, following xitca-web's design.
//!
//! A single router has one concrete context type `Ctx`. Instead of every
//! handler taking `&Ctx` and reaching into fields manually, a context type
//! can implement `BorrowState<T>` for each piece of state it owns. Handlers
//! then request exactly the pieces they need via [`StateRef`] /
//! [`StateOwn`]. All extraction is resolved at compile time — there is no
//! `Box<dyn Any>` and no runtime type lookup, so dispatch allocation is
//! unchanged.
//!
//! `#[derive(fnrpc::State)]` with `#[borrow]` on fields generates the
//! `BorrowState<T>` impls (see `fnrpc-macros`).

use std::ops::Deref;

/// Borrow a typed field out of the application context.
///
/// Blanket impl for `T` itself, plus `Box<T>` / `Rc<T>` / `Arc<T>` — the
/// same ergonomics xitca-web provides.
pub trait BorrowState<T: ?Sized> {
    fn borrow_state(&self) -> &T;
}

impl<T: ?Sized> BorrowState<T> for T {
    #[inline]
    fn borrow_state(&self) -> &T {
        self
    }
}

macro_rules! pointer_impl {
    ($t:path) => {
        impl<T: ?Sized> BorrowState<T> for $t {
            #[inline]
            fn borrow_state(&self) -> &T {
                &**self
            }
        }
    };
}

pointer_impl!(Box<T>);
pointer_impl!(std::rc::Rc<T>);
pointer_impl!(std::sync::Arc<T>);

/// Borrowed reference to a typed piece of application state.
#[derive(Debug)]
pub struct StateRef<'a, T: ?Sized>(pub &'a T);

impl<T: ?Sized> Deref for StateRef<'_, T> {
    type Target = T;
    #[inline]
    fn deref(&self) -> &T {
        self.0
    }
}

/// Cloned piece of application state.
#[derive(Debug)]
pub struct StateOwn<T>(pub T);

impl<T> Deref for StateOwn<T> {
    type Target = T;
    #[inline]
    fn deref(&self) -> &T {
        &self.0
    }
}

/// Extract a borrowed state field from a context.
#[inline]
pub fn state_ref<'a, Ctx, T: ?Sized>(ctx: &'a Ctx) -> StateRef<'a, T>
where
    Ctx: BorrowState<T>,
{
    StateRef(ctx.borrow_state())
}

/// Extract a cloned state field from a context.
#[inline]
pub fn state_owned<Ctx, T>(ctx: &Ctx) -> StateOwn<T>
where
    Ctx: BorrowState<T>,
    T: Clone,
{
    StateOwn(ctx.borrow_state().clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    struct AppCtx {
        count: u32,
    }
    impl BorrowState<u32> for AppCtx {
        fn borrow_state(&self) -> &u32 {
            &self.count
        }
    }

    #[test]
    fn borrows_typed_field() {
        let ctx = AppCtx { count: 7 };
        let StateRef(n) = state_ref::<_, u32>(&ctx);
        assert_eq!(*n, 7);
    }

    #[test]
    fn owns_cloned_field() {
        let ctx = AppCtx { count: 9 };
        let StateOwn(n) = state_owned::<_, u32>(&ctx);
        assert_eq!(n, 9);
    }
}
