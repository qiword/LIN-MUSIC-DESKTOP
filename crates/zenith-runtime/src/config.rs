//! 运行时配置与校验。

use std::fmt;

use crate::assets::parse_app_url;

/// 运行时启动配置。
#[derive(Debug, Clone)]
pub struct RuntimeConfig {
    /// 应用标识（窗口 app_id / 同源身份）。
    pub app_id: String,
    /// 页面标题。
    pub title: String,
    /// 初始加载的 `app://` URL。
    pub initial_url: String,
    /// 初始视口宽（物理像素）。
    pub width: u32,
    /// 初始视口高（物理像素）。
    pub height: u32,
    /// 每逻辑像素对应的物理像素。
    pub scale_factor: f64,
    /// 是否请求透明背景（无边框/悬浮组件用）。
    pub transparent: bool,
}

impl RuntimeConfig {
    /// 用应用标识与初始视口创建配置。
    pub fn new(app_id: impl Into<String>, width: u32, height: u32) -> Self {
        let app_id = app_id.into();
        Self {
            title: app_id.clone(),
            app_id,
            initial_url: "app://localhost/index.html".to_owned(),
            width,
            height,
            scale_factor: 1.0,
            transparent: false,
        }
    }

    /// 覆盖初始 URL。
    pub fn with_initial_url(mut self, url: impl Into<String>) -> Self {
        self.initial_url = url.into();
        self
    }

    /// 覆盖标题。
    pub fn with_title(mut self, title: impl Into<String>) -> Self {
        self.title = title.into();
        self
    }

    /// 覆盖缩放因子。
    pub fn with_scale_factor(mut self, scale_factor: f64) -> Self {
        self.scale_factor = scale_factor;
        self
    }

    /// 请求透明背景。
    pub fn with_transparent(mut self, transparent: bool) -> Self {
        self.transparent = transparent;
        self
    }

    /// 校验配置；错误在启动期暴露，而不是等到第一帧才失败。
    pub fn validate(&self) -> Result<(), ConfigError> {
        if self.app_id.trim().is_empty() {
            return Err(ConfigError::EmptyAppId);
        }
        if self.width == 0 || self.height == 0 {
            return Err(ConfigError::ZeroSize {
                width: self.width,
                height: self.height,
            });
        }
        if !self.scale_factor.is_finite() || self.scale_factor <= 0.0 {
            return Err(ConfigError::InvalidScaleFactor(self.scale_factor));
        }
        parse_app_url(&self.initial_url).map_err(|error| ConfigError::InvalidInitialUrl {
            url: self.initial_url.clone(),
            reason: error.to_string(),
        })?;
        Ok(())
    }
}

/// 配置错误。
#[derive(Debug, Clone, PartialEq)]
pub enum ConfigError {
    /// `app_id` 为空。
    EmptyAppId,
    /// 视口宽或高为 0。
    ZeroSize { width: u32, height: u32 },
    /// 缩放因子不是正的有限数。
    InvalidScaleFactor(f64),
    /// 初始 URL 不是合法的 `app://` URL。
    InvalidInitialUrl { url: String, reason: String },
}

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::EmptyAppId => write!(f, "app_id 不能为空"),
            Self::ZeroSize { width, height } => write!(f, "视口尺寸不能为 0：{width}x{height}"),
            Self::InvalidScaleFactor(scale) => {
                write!(f, "缩放因子必须是正的有限数：{scale}")
            }
            Self::InvalidInitialUrl { url, reason } => {
                write!(f, "初始 URL 非法（{url}）：{reason}")
            }
        }
    }
}

impl std::error::Error for ConfigError {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_config_is_valid() {
        let config = RuntimeConfig::new("zenith-shell", 1280, 720);
        assert!(config.validate().is_ok());
        assert_eq!(config.initial_url, "app://localhost/index.html");
        assert_eq!(config.title, "zenith-shell");
    }

    #[test]
    fn rejects_zero_viewport() {
        let config = RuntimeConfig::new("app", 0, 720);
        assert_eq!(
            config.validate(),
            Err(ConfigError::ZeroSize {
                width: 0,
                height: 720
            })
        );
    }

    #[test]
    fn rejects_non_positive_scale() {
        let config = RuntimeConfig::new("app", 100, 100).with_scale_factor(0.0);
        assert_eq!(config.validate(), Err(ConfigError::InvalidScaleFactor(0.0)));
    }

    #[test]
    fn rejects_foreign_initial_url() {
        let config =
            RuntimeConfig::new("app", 100, 100).with_initial_url("https://example.com/index.html");
        assert!(matches!(
            config.validate(),
            Err(ConfigError::InvalidInitialUrl { .. })
        ));
    }

    #[test]
    fn rejects_blank_app_id_and_non_finite_scale() {
        let blank = RuntimeConfig::new("   ", 100, 100);
        assert_eq!(blank.validate(), Err(ConfigError::EmptyAppId));
        for scale in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY, -1.0] {
            let config = RuntimeConfig::new("app", 100, 100).with_scale_factor(scale);
            assert!(
                matches!(
                    config.validate(),
                    Err(ConfigError::InvalidScaleFactor(v)) if v.is_nan() || v == scale
                ),
                "scale={scale} 应被拒绝"
            );
        }
    }

    #[test]
    fn builder_overrides_and_custom_valid_url() {
        let config = RuntimeConfig::new("app", 800, 600)
            .with_title("自定义标题")
            .with_scale_factor(2.0)
            .with_transparent(true)
            .with_initial_url("app://localhost/css/main.css?x=1");
        assert_eq!(config.title, "自定义标题");
        assert_eq!(config.scale_factor, 2.0);
        assert!(config.transparent);
        assert_eq!(config.validate(), Ok(()));
    }

    #[test]
    fn config_error_display_is_readable() {
        assert!(ConfigError::EmptyAppId.to_string().contains("app_id"));
        assert!(
            ConfigError::ZeroSize {
                width: 0,
                height: 1
            }
            .to_string()
            .contains("0x1")
        );
        assert!(
            ConfigError::InvalidScaleFactor(f64::NAN)
                .to_string()
                .contains("NaN")
        );
        assert!(
            ConfigError::InvalidInitialUrl {
                url: "http://x".to_owned(),
                reason: "不是 app://".to_owned(),
            }
            .to_string()
            .contains("http://x")
        );
    }
}
