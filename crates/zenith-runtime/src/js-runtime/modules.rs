//! 内存资产表上的 ES 模块加载器（供 QuickJS 的 `import` 与动态 `import()` 使用）。
//!
//! - **解析**：把相对 specifier（`./x.js`、`../chunks/y.js`）按当前模块路径归一化为
//!   资产表路径（`app://localhost/` 前缀视为根）；
//! - **加载**：优先用预编译 QuickJS 字节码，没有时回退到资产表源码编译。
//!
//! 找不到资产直接报错。

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;

use rquickjs::loader::{ImportAttributes, Loader, Resolver};
use rquickjs::{Ctx, Error as JsRqError, Module, Result as JsResult};

/// 共享的模块资产表：相对路径（无前导 `/`）→ 模块源码。
pub type ModuleAssets = Rc<RefCell<BTreeMap<String, String>>>;

/// 预编译的 QuickJS 模块字节码表（构建期 `Module::write` 产出）；字节码优先于源码。
pub type ModuleBytecode = Rc<RefCell<BTreeMap<String, &'static [u8]>>>;

/// 归一化 `base` 模块下引用 `name` 得到的资产路径（不带前导 `/`）；越出根时返回 `None`。
pub fn resolve_module_path(base: &str, name: &str) -> Option<String> {
    let name = name.split(['?', '#']).next().unwrap_or(name);
    // app:// / http(s):// 等需要剥离 origin，统一当成资产根路径。
    let name: std::borrow::Cow<'_, str> = if let Some(rest) = name.strip_prefix("app://localhost/")
    {
        std::borrow::Cow::Owned(format!("/{rest}"))
    } else if let Some(rest) = name
        .strip_prefix("http://localhost/")
        .or_else(|| name.strip_prefix("https://localhost/"))
    {
        std::borrow::Cow::Owned(format!("/{rest}"))
    } else {
        std::borrow::Cow::Borrowed(name)
    };
    let name: &str = &name;

    let mut parts: Vec<&str> = Vec::new();
    if !name.starts_with('/') {
        // 相对 specifier（`.` 开头）：先加入 base 的目录部分；
        // 裸 specifier（`foo`）不是相对引用，按根路径尝试（parts 保持空）。
        if name.starts_with('.') {
            let dir = match base.rfind('/') {
                Some(index) => &base[..index],
                None => "",
            };
            parts.extend(dir.split('/').filter(|s| !s.is_empty()));
        }
    }
    for segment in name.split('/') {
        match segment {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            other => parts.push(other),
        }
    }
    if parts.is_empty() {
        None
    } else {
        Some(parts.join("/"))
    }
}

/// 资产表模块解析器 + 加载器。
#[derive(Clone)]
pub struct AssetModuleLoader {
    assets: ModuleAssets,
    bytecode: Option<ModuleBytecode>,
}

impl AssetModuleLoader {
    pub fn new(assets: ModuleAssets) -> Self {
        Self {
            assets,
            bytecode: None,
        }
    }

    /// 附带预编译字节码表（字码优先）。
    pub fn with_bytecode(mut self, bytecode: ModuleBytecode) -> Self {
        self.bytecode = Some(bytecode);
        self
    }
}

impl Resolver for AssetModuleLoader {
    fn resolve<'js>(
        &mut self,
        _ctx: &Ctx<'js>,
        base: &str,
        name: &str,
        _attributes: Option<ImportAttributes<'js>>,
    ) -> JsResult<String> {
        resolve_module_path(base, name).ok_or_else(|| JsRqError::new_resolving(base, name))
    }
}

impl Loader for AssetModuleLoader {
    fn load<'js>(
        &mut self,
        ctx: &Ctx<'js>,
        name: &str,
        _attributes: Option<ImportAttributes<'js>>,
    ) -> JsResult<Module<'js>> {
        // 1) 预编译字节码优先（`Module::load` 免编译）。
        if let Some(bytecode) = self.bytecode.as_ref()
            && let Some(bytes) = bytecode.borrow().get(name).copied()
        {
            // SAFETY: 字节码由 `build.rs` 在同一 rquickjs/QuickJS 版本与目标架构下生成。
            #[allow(unsafe_code)]
            return Ok(unsafe { Module::load(ctx.clone(), bytes)? });
        }
        // 2) 回退：从源码即时编译。
        let source = self
            .assets
            .borrow()
            .get(name)
            .cloned()
            .ok_or_else(|| JsRqError::new_loading(name))?;
        Module::declare(ctx.clone(), name, source)
    }
}

#[cfg(test)]
mod tests {
    use super::resolve_module_path;

    #[test]
    fn resolves_relative_specifiers() {
        let base = "_app/immutable/entry/start.abc.js";
        assert_eq!(
            resolve_module_path(base, "./chunks/x.js").as_deref(),
            Some("_app/immutable/entry/chunks/x.js")
        );
        assert_eq!(
            resolve_module_path(base, "../chunks/x.js").as_deref(),
            Some("_app/immutable/chunks/x.js")
        );
        assert_eq!(
            resolve_module_path(base, "/_app/immutable/nodes/0.js").as_deref(),
            Some("_app/immutable/nodes/0.js")
        );
        assert_eq!(
            resolve_module_path("_app/immutable/chunks/a.js", "./b.js").as_deref(),
            Some("_app/immutable/chunks/b.js")
        );
    }

    #[test]
    fn rejects_escaping_root() {
        assert_eq!(resolve_module_path("a.js", "../x.js"), None);
        assert_eq!(
            resolve_module_path("a.js", "./x.js").as_deref(),
            Some("x.js")
        );
    }

    #[test]
    fn strips_query_and_hash() {
        assert_eq!(
            resolve_module_path("a.js", "./b.js?v=1#x").as_deref(),
            Some("b.js")
        );
    }

    #[test]
    fn strips_origins_and_handles_bare_specifiers() {
        let base = "_app/immutable/entry/start.abc.js";
        assert_eq!(
            resolve_module_path(base, "app://localhost/_app/a.js").as_deref(),
            Some("_app/a.js")
        );
        assert_eq!(
            resolve_module_path(base, "http://localhost/x/y.js").as_deref(),
            Some("x/y.js")
        );
        assert_eq!(
            resolve_module_path(base, "https://localhost/x/y.js").as_deref(),
            Some("x/y.js")
        );
        // 裸 specifier（非 `.` 开头）按根路径而非 base 目录解析。
        assert_eq!(
            resolve_module_path(base, "chunks/a.js").as_deref(),
            Some("chunks/a.js")
        );
        // `..` 可回退到 base 目录之外，但越出根返回 None。
        assert_eq!(
            resolve_module_path("_app/a/b.js", "../../x.js").as_deref(),
            Some("x.js")
        );
        assert_eq!(resolve_module_path("_app/a/b.js", "../../../x.js"), None);
        // 点文件与空路径。
        assert_eq!(
            resolve_module_path(base, "./.x.js").as_deref(),
            Some("_app/immutable/entry/.x.js")
        );
        assert_eq!(
            resolve_module_path(base, ".").as_deref(),
            Some("_app/immutable/entry")
        );
    }
}
