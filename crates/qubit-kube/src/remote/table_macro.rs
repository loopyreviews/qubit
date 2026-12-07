//! `rpcs!`: one entry per remote function, expanded into both halves.
//!
//! ```text
//! calls {
//!     name(arg: WireType, ...) -> Ret, write = <bool expr over the args> => { <native body> };
//! }
//! streams {
//!     name(arg: WireType, ...) -> Ret, item = Item, write = <bool expr>, |tx| { <native body> };
//! }
//! ```
//!
//! - Browser (`wasm32`): `rpc::name(args...) -> anyhow::Result<Ret>` posts the arguments as a JSON
//!   object to `/api/kube/call/name`; `rpc::name(args..., sink) -> anyhow::Result<Option<Ret>>`
//!   reads `/api/kube/stream/name`, handing each item to `sink` as `Some(item)` (and `None` on
//!   a keep-alive) until it returns `false` (`Ok(None)`: the receiver went away).
//! - Host (native): `dispatch::call` / `dispatch::stream` decode the same arguments, refuse an
//!   entry whose `write` is true unless writes are allowed, and run the body: an
//!   `anyhow::Result<Ret>` (with `.await`s inside). A stream body gets `tx`, an
//!   `UnboundedSender<Item>`, and runs on its own Tokio task, aborted when the reader goes away.
//!
//! Argument and return types are the wire types: owned (`String` for `&str`), and
//! `Serialize + Deserialize`.

macro_rules! rpcs {
    (
        calls {
            $(
                $(#[doc = $cdoc:literal])*
                $cname:ident ( $($carg:ident : $cty:ty),* $(,)? ) -> $cret:ty, write = $cw:expr => $cbody:block ;
            )*
        }
        streams {
            $(
                $(#[doc = $sdoc:literal])*
                $sname:ident ( $($sarg:ident : $sty:ty),* $(,)? ) -> $sret:ty, item = $sitem:ty, write = $sw:expr, |$tx:ident| $sbody:block ;
            )*
        }
    ) => {
        /// Every call's name, for the host's listing and tests.
        pub(crate) const CALLS: &[&str] = &[$(stringify!($cname)),*];
        /// Every stream's name.
        pub(crate) const STREAMS: &[&str] = &[$(stringify!($sname)),*];

        #[cfg(target_arch = "wasm32")]
        #[allow(clippy::too_many_arguments)]
        pub(crate) mod rpc {
            use super::*;

            $(
                $(#[doc = $cdoc])*
                pub(crate) async fn $cname($($carg: $cty),*) -> anyhow::Result<$cret> {
                    #[derive(serde::Serialize)]
                    struct Args { $($carg: $cty),* }
                    crate::remote::client::call(stringify!($cname), &Args { $($carg),* }).await
                }
            )*

            $(
                $(#[doc = $sdoc])*
                pub(crate) async fn $sname(
                    $($sarg: $sty,)*
                    sink: impl FnMut(Option<$sitem>) -> bool,
                ) -> anyhow::Result<Option<$sret>> {
                    #[derive(serde::Serialize)]
                    struct Args { $($sarg: $sty),* }
                    crate::remote::client::stream(stringify!($sname), &Args { $($sarg),* }, sink).await
                }
            )*
        }

        #[cfg(not(target_arch = "wasm32"))]
        #[allow(unused_variables, clippy::too_many_arguments)]
        pub(crate) mod dispatch {
            use super::*;
            use crate::remote::WireErr;
            use crate::remote::host::{Ndjson, bad_args, encode, ndjson, read_only, unknown};

            pub(crate) async fn call(
                name: &str,
                args: serde_json::Value,
                allow_writes: bool,
            ) -> Result<serde_json::Value, WireErr> {
                match name {
                    $(
                        stringify!($cname) => {
                            #[derive(serde::Deserialize)]
                            struct Args { $($carg: $cty),* }
                            let Args { $($carg),* } = serde_json::from_value(args).map_err(bad_args)?;
                            if !allow_writes && { $cw } {
                                return Err(read_only());
                            }
                            let out: anyhow::Result<$cret> = async { $cbody }.await;
                            encode(out?)
                        }
                    )*
                    _ => Err(unknown(name)),
                }
            }

            pub(crate) fn stream(
                name: &str,
                args: serde_json::Value,
                allow_writes: bool,
            ) -> Result<Ndjson, WireErr> {
                match name {
                    $(
                        stringify!($sname) => {
                            #[derive(serde::Deserialize)]
                            struct Args { $($sarg: $sty),* }
                            let Args { $($sarg),* } = serde_json::from_value(args).map_err(bad_args)?;
                            if !allow_writes && { $sw } {
                                return Err(read_only());
                            }
                            let ($tx, rx) = tokio::sync::mpsc::unbounded_channel::<$sitem>();
                            let task = tokio::spawn(async move {
                                let out: anyhow::Result<$sret> = async move { $sbody }.await;
                                encode(out?)
                            });
                            Ok(ndjson(rx, task))
                        }
                    )*
                    _ => Err(unknown(name)),
                }
            }
        }
    };
}
