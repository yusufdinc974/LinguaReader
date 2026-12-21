//! `#[tauri::command]` for the native build: the functions are called directly, so it changes nothing.
use proc_macro::TokenStream;

#[proc_macro_attribute]
pub fn command(_attr: TokenStream, item: TokenStream) -> TokenStream {
    item
}
