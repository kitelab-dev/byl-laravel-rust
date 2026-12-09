use std::time::Duration;

use laravel::config::Section;
use laravel::container::{Inject, singleton};
use laravel::http::Method;
use laravel::http::client::{self, PendingRequest};
use serde::Serialize;
use serde_json::Value;

use crate::config::{BylConfig, filled};
use crate::data::fields::Fields;
use crate::endpoints::{BillingPortal, Checkouts, Customers, Invoices, Payments, Subscriptions};
use crate::error::{ApiError, Error, Result};

/// Byl's merchant API for one project (<https://byl.mn/docs/api>).
///
/// Inject it (`Inject<Byl>`) or resolve it with [`Byl::resolve`]; it's built from [`BylConfig`].
/// [`project`](Self::project) and [`with_token`](Self::with_token) reach other projects.
///
/// A failed request is attempted again, up to `BYL_RETRY_TIMES` attempts in all, only when that
/// can't do harm: a `GET` or `DELETE` after a connection error, a `429` or a `5xx`, but a `POST`
/// only after a `429` or `503`, which Byl answers before doing anything. Byl has no idempotency
/// keys, so resending a `POST` whose response was lost could create a second checkout.
#[derive(Clone, Debug)]
pub struct Byl {
    base_url: String,
    token: Option<String>,
    project_id: Option<String>,
    timeout: Duration,
    retry_times: u32,
    retry_sleep: Duration,
}

#[singleton]
async fn byl(config: Section<BylConfig>) -> laravel::Result<Byl> {
    Ok(Byl::new(&config))
}

impl Byl {
    pub fn new(config: &BylConfig) -> Self {
        Self {
            base_url: config.base_url.trim_end_matches('/').to_owned(),
            token: config.token.clone().filter(|_| filled(&config.token)),
            project_id: config.project_id.clone().filter(|_| filled(&config.project_id)),
            timeout: Duration::from_secs(config.timeout),
            retry_times: config.retry_times,
            retry_sleep: Duration::from_millis(config.retry_sleep),
        }
    }

    /// The application's client, from the container.
    pub async fn resolve() -> laravel::Result<Inject<Byl>> {
        laravel::resolve::<Byl>().await
    }

    /// A client for another project, with the same token.
    pub fn project(&self, project_id: impl ToString) -> Byl {
        Byl {
            project_id: Some(project_id.to_string()),
            ..self.clone()
        }
    }

    /// A client with another token, for the same project.
    pub fn with_token(&self, token: impl Into<String>) -> Byl {
        Byl {
            token: Some(token.into()),
            ..self.clone()
        }
    }

    /// Whether both the token and the project are set.
    pub fn has_credentials(&self) -> bool {
        self.token.is_some() && self.project_id.is_some()
    }

    pub fn project_id(&self) -> Option<&str> {
        self.project_id.as_deref()
    }

    pub fn base_url(&self) -> &str {
        &self.base_url
    }

    /// The full URL of an endpoint of the project.
    pub fn url(&self, path: &str) -> Result<String> {
        let project = self
            .project_id
            .as_deref()
            .ok_or(Error::NotConfigured("BYL_PROJECT_ID"))?;

        Ok(format!(
            "{}/api/v1/projects/{project}/{}",
            self.base_url,
            path.trim_start_matches('/')
        ))
    }

    pub fn checkouts(&self) -> Checkouts<'_> {
        Checkouts(self)
    }

    pub fn customers(&self) -> Customers<'_> {
        Customers(self)
    }

    pub fn invoices(&self) -> Invoices<'_> {
        Invoices(self)
    }

    pub fn payments(&self) -> Payments<'_> {
        Payments(self)
    }

    pub fn subscriptions(&self) -> Subscriptions<'_> {
        Subscriptions(self)
    }

    pub fn billing_portal(&self) -> BillingPortal<'_> {
        BillingPortal(self)
    }

    /// `GET` an endpoint, returning the whole JSON response. `None` query values are left out.
    pub async fn get(&self, path: &str, query: impl Serialize) -> Result<Value> {
        let query = serde_json::to_value(query).unwrap_or(Value::Null);
        let has_query = query.as_object().is_some_and(|query| !query.is_empty());

        self.send(Method::GET, path, |request| match has_query {
            true => request.query(query),
            false => request,
        })
        .await
    }

    /// `POST` a JSON body to an endpoint, returning the whole JSON response.
    pub async fn post(&self, path: &str, body: impl Serialize) -> Result<Value> {
        self.send(Method::POST, path, |request| request.json(body)).await
    }

    pub async fn delete(&self, path: &str) -> Result<Value> {
        self.send(Method::DELETE, path, |request| request).await
    }

    async fn send(
        &self,
        method: Method,
        path: &str,
        with: impl FnOnce(PendingRequest) -> PendingRequest,
    ) -> Result<Value> {
        let url = self.url(path)?;
        let token = self.token.as_deref().ok_or(Error::NotConfigured("BYL_TOKEN"))?;

        let mut request = client::PendingRequest::new()
            .request(method.clone(), url)
            .token(token)
            .accept_json()
            .timeout(self.timeout)
            .ensure_successful();
        if self.retry_times > 1 {
            let post = method == Method::POST;
            request = request
                .retry(self.retry_times, self.retry_sleep)
                .retry_when(move |error, _attempt| retryable(error, post));
        }

        match with(request).await {
            Ok(response) => Ok(response.json()?),
            Err(client::Error::Status(response)) => Err(api_error(&response, &method, path)),
            Err(error) => Err(error.into()),
        }
    }
}

fn retryable(error: &client::Error, post: bool) -> bool {
    match error {
        client::Error::Connection(_) => !post,
        client::Error::Status(response) => {
            let status = response.status().as_u16();
            match post {
                true => matches!(status, 429 | 503),
                false => status == 429 || status >= 500,
            }
        }
        _ => false,
    }
}

fn api_error(response: &client::Response, method: &Method, path: &str) -> Error {
    let status = response.status().as_u16();
    if status == 404 {
        return Error::NotFound;
    }

    let body: Value = response.json().unwrap_or_default();
    let data = Fields(&body);
    let message = data
        .string("message")
        .filter(|message| !message.is_empty())
        .unwrap_or_else(|| format!("Byl API {method} {path} responded HTTP {status}"));
    let errors = data
        .object("errors")
        .and_then(Value::as_object)
        .into_iter()
        .flatten()
        .map(|(field, messages)| {
            let messages = match messages {
                Value::Array(messages) => messages.iter().filter_map(crate::data::fields::string).collect(),
                other => crate::data::fields::string(other).into_iter().collect(),
            };
            (field.clone(), messages)
        })
        .collect();

    Error::Status(Box::new(ApiError {
        status,
        message,
        code: data.string("error"),
        errors,
        retry_after: response
            .header("retry-after")
            .and_then(|value| value.trim().parse().ok()),
    }))
}

/// The `data` of a response, where Laravel's API resources put the object.
pub(crate) fn data(response: &Value) -> &Value {
    response.get("data").unwrap_or(&Value::Null)
}
