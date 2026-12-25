// The handlers a service mounts on /api/v1/config, as a macro.
//
// The logic of each route is a function in `api`. What stands in front of it is
// the same in every service too: which parts of the request it takes, and what
// the OpenAPI document says about it. That part cannot be a function here, not
// even a generic one, because `#[utoipa::path]` writes the names of the
// service's own types (its summary, its reload report) into the document, and
// it only sees them where they are concrete.
//
// So this is a macro: `macro_rules!` is a template the compiler fills in where
// it is called, before it checks any types. Calling it in a module of the
// service writes the seven handlers there, as if they had been typed there by
// hand:
//
//   config_rs::config_handlers! {
//       state: Arc<AppState>,
//       auth: AuthContext,
//       keys: ApiKeys,
//       host: Host,
//       summary: ConfigSummary,
//       report: ReloadInfo,
//       file: "Path inside the configuration directory, e.g. git/infra.yaml (slashes allowed)",
//   }
//
// - `state`: the router's state; `auth` and `keys`: the request extensions with
//   who is calling and the API keys in force
// - `host`: a struct with exactly the fields `state` and `keys`, of those types,
//   which implements `ConfigHost`. Each request builds one.
// - `summary` and `report`: the `Summary` and `Report` of that `ConfigHost`
// - `file`: what the document says about the file's path, with an example of
//   the service's own
//
// The handlers are `get_config`, `get_config_file`, `put_config`,
// `put_config_file`, `delete_config_file`, `validate_config` and
// `reload_config`: the service names them in its router and in its document. It
// needs `axum` and `utoipa` among its own dependencies, since the code is
// compiled as its own.
//
// How to read it: `$state:ty` takes a type and `$host:ident` a name, each used
// below by the same `$name`; `$crate` is this crate, whatever the caller has
// imported; and a path starting with `::` is a crate, never a module of the
// caller that happens to have the same name.
#[macro_export]
macro_rules! config_handlers {
    (
        state: $state:ty,
        auth: $auth:ty,
        keys: $keys:ty,
        host: $host:ident,
        summary: $summary:ident,
        report: $report:ident,
        file: $file:literal $(,)?
    ) => {
        #[utoipa::path(
            get,
            path = "/api/v1/config",
            tag = "Configuration",
            responses(
                (status = 200, description = "The configuration directory: every file with its hash, whether it still loads, and whether the process is running it", body = $crate::ConfigInventory),
                (status = 403, description = "Not an admin key, or the configuration API is disabled", body = $crate::ErrorBody)
            )
        )]
        pub async fn get_config(
            ::axum::extract::State(state): ::axum::extract::State<$state>,
            ::axum::Extension(auth): ::axum::Extension<$auth>,
            ::axum::Extension(keys): ::axum::Extension<$keys>,
        ) -> Result<::axum::Json<$crate::ConfigInventory>, $crate::ApiError> {
            $crate::api::get_config(
                &$host { state, keys },
                &auth,
            )
        }

        #[utoipa::path(
            get,
            path = "/api/v1/config/{file}",
            tag = "Configuration",
            params(("file" = String, Path, description = $file)),
            responses(
                (status = 200, description = "The file, verbatim. The ETag is the sha256 of the bytes — send it back as If-Match to write safely", body = String, content_type = "application/yaml"),
                (status = 304, description = "If-None-Match matched: unchanged"),
                (status = 403, description = "Not an admin key, or the configuration API is disabled", body = $crate::ErrorBody),
                (status = 404, description = "Not a configuration file, or not present", body = $crate::ErrorBody)
            )
        )]
        pub async fn get_config_file(
            ::axum::extract::State(state): ::axum::extract::State<$state>,
            ::axum::Extension(auth): ::axum::Extension<$auth>,
            ::axum::Extension(keys): ::axum::Extension<$keys>,
            ::axum::extract::Path(file): ::axum::extract::Path<String>,
            headers: ::axum::http::HeaderMap,
        ) -> Result<::axum::response::Response, $crate::ApiError> {
            $crate::api::get_config_file(
                &$host { state, keys },
                &auth,
                &file,
                &headers,
            )
        }

        #[utoipa::path(
            put,
            path = "/api/v1/config/{file}",
            tag = "Configuration",
            params(
                ("file" = String, Path, description = $file),
                ("reload" = Option<bool>, Query, description = "Apply to the running process as part of the write")
            ),
            request_body(content = String, description = "The file's new contents, verbatim YAML", content_type = "application/yaml"),
            responses(
                (status = 200, description = "Written — and applied, if reload was asked for", body = $crate::WriteResult<$summary, $report>),
                (status = 400, description = "The directory would not load with this file in it. Nothing was written", body = $crate::ConfigRejected),
                (status = 403, description = "Not an admin key, or the configuration API is disabled", body = $crate::ErrorBody),
                (status = 404, description = "Not a configuration file", body = $crate::ErrorBody),
                (status = 409, description = "Applying it would break the running process (a key's env var is missing, or authentication would be turned off)", body = $crate::ErrorBody),
                (status = 412, description = "If-Match did not match the file's current ETag", body = $crate::ErrorBody)
            )
        )]
        pub async fn put_config_file(
            ::axum::extract::State(state): ::axum::extract::State<$state>,
            ::axum::Extension(auth): ::axum::Extension<$auth>,
            ::axum::Extension(keys): ::axum::Extension<$keys>,
            ::axum::extract::Path(file): ::axum::extract::Path<String>,
            ::axum::extract::Query(query): ::axum::extract::Query<$crate::ReloadQuery>,
            headers: ::axum::http::HeaderMap,
            body: String,
        ) -> Result<::axum::response::Response, $crate::ApiError> {
            let host = $host { state, keys };
            $crate::api::put_config_file(&host, &auth, &file, query.reload, &headers, body)
        }

        #[utoipa::path(
            delete,
            path = "/api/v1/config/{file}",
            tag = "Configuration",
            params(
                ("file" = String, Path, description = $file),
                ("reload" = Option<bool>, Query, description = "Apply to the running process as part of the delete")
            ),
            responses(
                (status = 200, description = "Removed — and applied, if reload was asked for", body = $crate::WriteResult<$summary, $report>),
                (status = 400, description = "The directory would not load without it, or it is config.yaml. Nothing was removed", body = $crate::ConfigRejected),
                (status = 403, description = "Not an admin key, or the configuration API is disabled", body = $crate::ErrorBody),
                (status = 404, description = "Not a configuration file, or not present", body = $crate::ErrorBody),
                (status = 409, description = "Applying it would break the running process", body = $crate::ErrorBody),
                (status = 412, description = "If-Match did not match the file's current ETag", body = $crate::ErrorBody)
            )
        )]
        pub async fn delete_config_file(
            ::axum::extract::State(state): ::axum::extract::State<$state>,
            ::axum::Extension(auth): ::axum::Extension<$auth>,
            ::axum::Extension(keys): ::axum::Extension<$keys>,
            ::axum::extract::Path(file): ::axum::extract::Path<String>,
            ::axum::extract::Query(query): ::axum::extract::Query<$crate::ReloadQuery>,
            headers: ::axum::http::HeaderMap,
        ) -> Result<::axum::response::Response, $crate::ApiError> {
            let host = $host { state, keys };
            $crate::api::delete_config_file(&host, &auth, &file, query.reload, &headers)
        }

        #[utoipa::path(
            put,
            path = "/api/v1/config",
            tag = "Configuration",
            params(("reload" = Option<bool>, Query, description = "Apply to the running process as part of the write")),
            request_body = $crate::ConfigBundle,
            responses(
                (status = 200, description = "The whole directory was replaced — and applied, if reload was asked for", body = $crate::WriteResult<$summary, $report>),
                (status = 400, description = "The pushed directory would not load. Nothing was written", body = $crate::ConfigRejected),
                (status = 403, description = "Not an admin key, or the configuration API is disabled", body = $crate::ErrorBody),
                (status = 409, description = "Applying it would break the running process", body = $crate::ErrorBody),
                (status = 412, description = "If-Match did not match the directory ETag — someone else wrote first", body = $crate::ErrorBody)
            )
        )]
        pub async fn put_config(
            ::axum::extract::State(state): ::axum::extract::State<$state>,
            ::axum::Extension(auth): ::axum::Extension<$auth>,
            ::axum::Extension(keys): ::axum::Extension<$keys>,
            ::axum::extract::Query(query): ::axum::extract::Query<$crate::ReloadQuery>,
            headers: ::axum::http::HeaderMap,
            ::axum::Json(bundle): ::axum::Json<$crate::ConfigBundle>,
        ) -> Result<::axum::response::Response, $crate::ApiError> {
            let host = $host { state, keys };
            $crate::api::put_config(&host, &auth, query.reload, &headers, bundle)
        }

        #[utoipa::path(
            post,
            path = "/api/v1/config/validate",
            tag = "Configuration",
            request_body(content = $crate::ConfigBundle, description = "The directory to validate. Omit the body to validate what is on disk"),
            responses(
                (status = 200, description = "The verdict — valid or not, with every problem at once. Nothing is ever written", body = $crate::ValidationResult<$summary>),
                (status = 403, description = "Not an admin key, or the configuration API is disabled", body = $crate::ErrorBody),
                (status = 404, description = "The payload names a file the loader does not read", body = $crate::ErrorBody)
            )
        )]
        pub async fn validate_config(
            ::axum::extract::State(state): ::axum::extract::State<$state>,
            ::axum::Extension(auth): ::axum::Extension<$auth>,
            ::axum::Extension(keys): ::axum::Extension<$keys>,
            body: Option<::axum::Json<$crate::ConfigBundle>>,
        ) -> Result<
            ::axum::Json<$crate::ValidationResult<$summary>>,
            $crate::ApiError,
        > {
            let host = $host { state, keys };
            $crate::api::validate_config(&host, &auth, body.map(|::axum::Json(bundle)| bundle))
        }

        #[utoipa::path(
            post,
            path = "/api/v1/config/reload",
            tag = "Configuration",
            responses(
                (status = 200, description = "The directory on disk is now the running configuration", body = $report),
                (status = 400, description = "What is on disk does not load — the process keeps running what it had", body = $crate::ConfigRejected),
                (status = 403, description = "Not an admin key, or the configuration API is disabled", body = $crate::ErrorBody),
                (status = 409, description = "A key's env var is missing, or the reload would turn authentication off", body = $crate::ErrorBody)
            )
        )]
        pub async fn reload_config(
            ::axum::extract::State(state): ::axum::extract::State<$state>,
            ::axum::Extension(auth): ::axum::Extension<$auth>,
            ::axum::Extension(keys): ::axum::Extension<$keys>,
            headers: ::axum::http::HeaderMap,
        ) -> Result<::axum::response::Response, $crate::ApiError> {
            $crate::api::reload_config(
                &$host { state, keys },
                &auth,
                &headers,
            )
        }
    };
}
