mod activity_home;
mod app_home;
mod cache;
mod clean_result;

pub use activity_home::*;
pub use app_home::*;
pub use cache::*;
pub use clean_result::*;

pub const APP_HOME_ENV_VAR: &str = "TEAMY_ZEROGREP_HOME_DIR";
pub const APP_HOME_DIR_NAME: &str = "teamy-zerogrep";

pub const APP_CACHE_ENV_VAR: &str = "TEAMY_ZEROGREP_CACHE_DIR";
pub const APP_CACHE_DIR_NAME: &str = "teamy-zerogrep";

pub const APP_ACTIVITY_ENV_VAR: &str = "TEAMY_ZEROGREP_ACTIVITY_DIR";
