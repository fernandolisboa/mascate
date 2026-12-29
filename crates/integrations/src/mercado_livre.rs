//! Mercado Livre's adapter: the seller API answers with the Connection's
//! login, reports demand to the catalog, the owner's listings and
//! Promotions to commerce and their quality, questions, Reputation,
//! Reviews, Product Ads and a category's limits and trends to marketing,
//! publishes drafts, reads the owner's Orders and runs the channel's own
//! price automation for Automatic Repricing (ADR 0013, ADR 0033). Only
//! official endpoints; it writes on the owner's click (a listing's price,
//! its status or days to be ready, a draft, a confirmed answer, Promotion or
//! repricing) and the stock that follows the app's (ADR 0017).

mod ads;
mod answers;
mod availability;
mod billing;
mod copy;
mod offers;
mod orders;
mod payments;
mod promotions;
mod publisher;
mod quality;
mod questions;
mod repricing;
mod reputation;
mod sales_channel;
mod tokens;

use std::sync::Arc;
use std::time::Duration;

use mascate_catalog::{
    BestSeller, CatalogMatch, CategoryNode, Competition, DemandCategory, DemandSource,
};
use mascate_kernel::{Clock, Currency, ListingType, Money, PlatformError};
use mascate_platform::{SecretStore, http_agent};
use serde::de::DeserializeOwned;

use crate::answers::{MAX_DOCUMENT_BYTES, NO_REASON};
use crate::escaped::escaped;
use crate::retry::{Attempt, PAST_A_MINUTE, Pause, Repeats, ThreadPause, retrying};
use answers::{
    CategoryAnswer, CategoryRef, HighlightKind, Highlights, ItemAnswer, ListingPrice,
    ListingPrices, MultigetEntry, PredictedCategory, ProductAnswer, ProductItems, ProductSearch,
    UserProductAnswer, money,
};
use tokens::Tokens;

/// The API every request goes to, unless a test points elsewhere.
pub const API_URL: &str = "https://api.mercadolibre.com";

/// The Mercado Pago's API, which reports the payments of the owner's
/// Orders with the same login (ADR 0026).
pub const PAYMENTS_API_URL: &str = "https://api.mercadopago.com";

/// Mercado Livre Brasil, the only site the app sells on.
const SITE: &str = "MLB";

/// Listings read per catalog product: the first page is enough for a price
/// range, and `paging.total` still counts them all.
const COMPETITORS_PAGE: u32 = 50;

/// Mercado Livre Brasil's page where the seller authorizes the app.
pub const AUTHORIZATION_PAGE: &str = "https://auth.mercadolivre.com.br/authorization";

/// Mercado Livre asks every authorization for a `state`, which a web app
/// checks on its callback. The owner pastes the address back by hand, so no
/// forged callback can reach the app and a fixed value serves.
const STATE: &str = "mascate";

/// Catalog products read per search.
const SEARCH_LIMIT: u32 = 5;

/// Categories the predictor suggests per search: the most it gives.
const PREDICTIONS: u32 = 8;

/// Mercado Livre's seller API, as the owner's Connection sees it.
pub struct MercadoLivre {
    agent: ureq::Agent,
    api: String,
    payments_api: String,
    authorization_page: String,
    tokens: Tokens,
    pause: Arc<dyn Pause>,
}

/// What the browser lands on after the seller authorizes the app on
/// Mercado Livre's page: a one-time code.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SellerAuthorization {
    pub code: String,
}

impl SellerAuthorization {
    /// The code in the address the browser landed on, or in its query
    /// alone; `None` when it is missing or malformed.
    pub fn from_landing(address: &str) -> Option<Self> {
        crate::landing::code_in(address).map(|code| Self { code })
    }
}

impl MercadoLivre {
    /// The API at `api`, with the login kept in `store`.
    pub fn new(
        api: &str,
        user_agent: &str,
        store: Arc<dyn SecretStore>,
        clock: Arc<dyn Clock>,
    ) -> Self {
        Self {
            agent: http_agent(api, user_agent, Duration::from_secs(30)),
            api: api.trim_end_matches('/').to_owned(),
            payments_api: PAYMENTS_API_URL.to_owned(),
            authorization_page: AUTHORIZATION_PAGE.to_owned(),
            tokens: Tokens::new(store, clock),
            pause: Arc::new(ThreadPause),
        }
    }

    /// The same, waiting between retries with `pause`.
    pub fn with_pause(mut self, pause: Arc<dyn Pause>) -> Self {
        self.pause = pause;
        self
    }

    /// The same, asking the Mercado Pago's API at `api` instead, as a test
    /// or a development build pointing at a fake server does.
    pub fn with_payments_api(mut self, api: &str) -> Self {
        self.payments_api = api.trim_end_matches('/').to_owned();
        self
    }

    /// The same, sending the seller to the authorization page at `page`, as
    /// a development build pointing at a fake server does.
    pub fn with_authorization_page(mut self, page: &str) -> Self {
        self.authorization_page = page.to_owned();
        self
    }

    /// Mercado Livre's page where the seller logs in and authorizes the app,
    /// sending the browser to `redirect` with a code.
    pub fn authorization_url(&self, redirect: &str) -> Result<String, PlatformError> {
        let client = self.tokens.client_id()?;
        Ok(format!(
            "{}?response_type=code&client_id={}&redirect_uri={}&state={STATE}",
            self.authorization_page,
            escaped(client.expose()),
            escaped(redirect)
        ))
    }

    /// Trades the one-time code of `authorization`, given for `redirect`,
    /// for the seller's login, kept in the store before anything uses it.
    pub fn authorize(
        &self,
        authorization: &SellerAuthorization,
        redirect: &str,
    ) -> Result<(), PlatformError> {
        self.tokens.authorize(
            &self.agent,
            &self.api,
            self.pause.as_ref(),
            &authorization.code,
            redirect,
        )
    }

    /// The JSON answer to `GET path` with `query`.
    fn get<T: DeserializeOwned>(
        &self,
        path: &str,
        query: &[(&str, &str)],
    ) -> Result<T, PlatformError> {
        self.get_with(path, query, &[])
    }

    /// The JSON answer to `GET path` with `query` and the extra `headers`.
    fn get_with<T: DeserializeOwned>(
        &self,
        path: &str,
        query: &[(&str, &str)],
        headers: &[(&str, &str)],
    ) -> Result<T, PlatformError> {
        let response = self.signed(path, Repeats::Freely, |bearer| {
            self.getting(path, query, headers, bearer)
        })?;
        read_json(response)
    }

    /// The JSON answer to `GET path` with `query`; `None` while Mercado
    /// Livre answers 206, its data not complete yet.
    fn get_complete<T: DeserializeOwned>(
        &self,
        path: &str,
        query: &[(&str, &str)],
    ) -> Result<Option<T>, PlatformError> {
        let response = self.answered(path, Repeats::Freely, |bearer| {
            self.getting(path, query, &[], bearer)
        })?;
        match response.status().as_u16() {
            200 => read_json(response).map(Some),
            206 => Ok(None),
            _ => Err(failed(response, path)),
        }
    }

    fn getting(
        &self,
        path: &str,
        query: &[(&str, &str)],
        headers: &[(&str, &str)],
        bearer: &str,
    ) -> Result<ureq::http::Response<ureq::Body>, ureq::Error> {
        let mut request = self
            .agent
            .get(format!("{}{path}", self.api))
            .header("Accept", "application/json")
            .header("Authorization", bearer);
        for (name, value) in headers {
            request = request.header(*name, *value);
        }
        for (key, value) in query {
            request = request.query(key, value);
        }
        request.call()
    }

    /// The document Mercado Livre answers to `GET path` with `query`, in
    /// the `accept` media type, such as a PDF.
    fn get_bytes(
        &self,
        path: &str,
        query: &[(&str, &str)],
        accept: &str,
    ) -> Result<Vec<u8>, PlatformError> {
        let response = self.signed(path, Repeats::Freely, |bearer| {
            let mut request = self
                .agent
                .get(format!("{}{path}", self.api))
                .header("Accept", accept)
                .header("Authorization", bearer);
            for (key, value) in query {
                request = request.query(key, value);
            }
            request.call()
        })?;
        response
            .into_body()
            .into_with_config()
            .limit(MAX_DOCUMENT_BYTES)
            .read_to_vec()
            .map_err(|error| PlatformError::Failed(error.to_string()))
    }

    /// `PUT path` with the JSON `body`; Mercado Livre's answer is not read.
    fn put(&self, path: &str, body: &str) -> Result<(), PlatformError> {
        self.put_repeating(path, body, Repeats::AfterLimit)
    }

    fn put_repeating(&self, path: &str, body: &str, repeats: Repeats) -> Result<(), PlatformError> {
        self.signed(path, repeats, |bearer| {
            self.agent
                .put(format!("{}{path}", self.api))
                .header("Accept", "application/json")
                .header("Content-Type", "application/json")
                .header("Authorization", bearer)
                .send(body)
        })?;
        Ok(())
    }

    /// The JSON answer to `PUT path` with the JSON `body`.
    fn put_for<T: DeserializeOwned>(&self, path: &str, body: &str) -> Result<T, PlatformError> {
        let response = self.signed(path, Repeats::AfterLimit, |bearer| {
            self.agent
                .put(format!("{}{path}", self.api))
                .header("Accept", "application/json")
                .header("Content-Type", "application/json")
                .header("Authorization", bearer)
                .send(body)
        })?;
        read_json(response)
    }

    /// `DELETE path` with `query`; Mercado Livre's answer is not read.
    fn delete(&self, path: &str, query: &[(&str, &str)]) -> Result<(), PlatformError> {
        self.signed(path, Repeats::AfterLimit, |bearer| {
            let mut request = self
                .agent
                .delete(format!("{}{path}", self.api))
                .header("Accept", "application/json")
                .header("Authorization", bearer);
            for (key, value) in query {
                request = request.query(key, value);
            }
            request.call()
        })?;
        Ok(())
    }

    /// The JSON answer to `POST path` with the JSON `body`.
    fn post<T: DeserializeOwned>(&self, path: &str, body: &str) -> Result<T, PlatformError> {
        let response = self.signed(path, Repeats::AfterLimit, |bearer| {
            self.posting(path, bearer, body)
        })?;
        read_json(response)
    }

    fn posting(
        &self,
        path: &str,
        bearer: &str,
        body: &str,
    ) -> Result<ureq::http::Response<ureq::Body>, ureq::Error> {
        self.agent
            .post(format!("{}{path}", self.api))
            .header("Accept", "application/json")
            .header("Content-Type", "application/json")
            .header("Authorization", bearer)
            .send(body)
    }

    /// A successful answer to the request `send` makes with the
    /// Connection's access token; a request Mercado Livre refuses (400 or
    /// 403) carries its reason.
    fn signed(
        &self,
        path: &str,
        repeats: Repeats,
        send: impl Fn(&str) -> Result<ureq::http::Response<ureq::Body>, ureq::Error>,
    ) -> Result<ureq::http::Response<ureq::Body>, PlatformError> {
        let response = self.answered(path, repeats, send)?;
        match response.status().as_u16() {
            200 | 201 | 204 => Ok(response),
            _ => Err(failed(response, path)),
        }
    }

    /// The answer to the request `send` makes with the Connection's access
    /// token as its `Authorization` header, whatever its status, once the
    /// retries `repeats` allows run out. A token Mercado Livre turns down is
    /// renewed once before the login counts as expired.
    fn answered(
        &self,
        path: &str,
        repeats: Repeats,
        send: impl Fn(&str) -> Result<ureq::http::Response<ureq::Body>, ureq::Error>,
    ) -> Result<ureq::http::Response<ureq::Body>, PlatformError> {
        let mut renewed = false;
        loop {
            let token = self
                .tokens
                .access_token(&self.agent, &self.api, self.pause.as_ref())?;
            let bearer = format!("Bearer {}", token.expose());
            let response = retrying(self.pause.as_ref(), PAST_A_MINUTE, || {
                attempt(send(&bearer), path, repeats)
            })?;
            match response.status().as_u16() {
                401 if !renewed => {
                    self.tokens.forget(&token);
                    renewed = true;
                }
                401 => return Err(PlatformError::Expired),
                _ => return Ok(response),
            }
        }
    }

    /// What Mercado Livre keeps of a sale at `price` in `category` with
    /// `listing`.
    fn listing_price(
        &self,
        category: &str,
        price: Money,
        listing: ListingType,
    ) -> Result<ListingPrice, PlatformError> {
        let prices: ListingPrices = self.get(
            &format!("/sites/{SITE}/listing_prices"),
            &[
                ("price", &price.rounded().amount().to_string()),
                ("listing_type_id", sales_channel::listing_type_id(listing)),
                ("category_id", category),
            ],
        )?;
        prices
            .for_listing(sales_channel::listing_type_id(listing))
            .ok_or(PlatformError::NotFound)
    }

    fn product(&self, id: &str) -> Result<BestSeller, PlatformError> {
        let product: ProductAnswer = self.get(&format!("/products/{id}"), &[])?;
        Ok(BestSeller {
            id: product.id.clone(),
            position: 0,
            title: product.name,
            catalog_product: Some(product.id),
            price: product
                .buy_box_winner
                .and_then(|winner| money(&winner.price, &winner.currency_id)),
        })
    }

    fn user_product(&self, id: &str) -> Result<BestSeller, PlatformError> {
        let product: UserProductAnswer = self.get(&format!("/user-products/{id}"), &[])?;
        Ok(BestSeller {
            id: product.id,
            position: 0,
            title: product.name,
            catalog_product: product.catalog_product_id,
            price: None,
        })
    }

    /// Single listings, read in one request.
    fn items(&self, ids: &[&str]) -> Result<Vec<BestSeller>, PlatformError> {
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        let answers: Vec<MultigetEntry> = self.get(
            "/items",
            &[
                ("ids", &ids.join(",")),
                (
                    "attributes",
                    "id,title,price,currency_id,catalog_product_id",
                ),
            ],
        )?;
        Ok(answers
            .into_iter()
            .filter(|answer| answer.code == 200)
            .filter_map(|answer| answer.body::<ItemAnswer>().ok())
            .map(|item| BestSeller {
                price: money(&item.price, &item.currency_id),
                id: item.id,
                position: 0,
                title: item.title,
                catalog_product: item.catalog_product_id,
            })
            .collect())
    }
}

impl DemandSource for MercadoLivre {
    fn currency(&self) -> Currency {
        Currency::Brl
    }

    fn categories(&self) -> Result<Vec<DemandCategory>, PlatformError> {
        let categories: Vec<CategoryAnswer> =
            self.get(&format!("/sites/{SITE}/categories"), &[])?;
        Ok(categories
            .into_iter()
            .map(|category| DemandCategory {
                id: category.id,
                name: category.name,
            })
            .collect())
    }

    fn category(&self, category: &str) -> Result<CategoryNode, PlatformError> {
        // Ids go into the path; one from an answer that is not like MLB1234
        // never does.
        if category.is_empty() || !category.chars().all(|c| c.is_ascii_alphanumeric()) {
            return Err(PlatformError::NotFound);
        }
        let found: CategoryAnswer = self.get(&format!("/categories/{category}"), &[])?;
        let named = |category: CategoryRef| DemandCategory {
            id: category.id,
            name: category.name,
        };
        let path = found
            .path_from_root
            .into_iter()
            .filter(|step| step.id != found.id)
            .map(named)
            .collect();
        Ok(CategoryNode {
            category: DemandCategory {
                id: found.id,
                name: found.name,
            },
            path,
            children: found.children_categories.into_iter().map(named).collect(),
        })
    }

    /// Mercado Livre's category predictor, each suggestion looked up for its
    /// path; a suggestion Mercado Livre no longer knows is left out.
    fn find_categories(&self, words: &str) -> Result<Vec<CategoryNode>, PlatformError> {
        let predicted: Vec<PredictedCategory> = self.get(
            &format!("/sites/{SITE}/domain_discovery/search"),
            &[("q", words), ("limit", &PREDICTIONS.to_string())],
        )?;
        let mut found: Vec<CategoryNode> = Vec::new();
        for prediction in predicted {
            if found
                .iter()
                .any(|node| node.category.id == prediction.category_id)
            {
                continue;
            }
            match self.category(&prediction.category_id) {
                Ok(node) => found.push(node),
                Err(PlatformError::NotFound) => {}
                Err(error) => return Err(error),
            }
        }
        Ok(found)
    }

    /// Resolves each of the top 20 into a title, its catalog product and a
    /// price. An entry Mercado Livre no longer shows is left out.
    fn best_sellers(&self, category: &str) -> Result<Vec<BestSeller>, PlatformError> {
        let highlights: Highlights =
            match self.get(&format!("/highlights/{SITE}/category/{category}"), &[]) {
                // A category too small for a ranking has none.
                Err(PlatformError::NotFound) => return Ok(Vec::new()),
                other => other?,
            };
        let item_ids: Vec<&str> = highlights
            .content
            .iter()
            .filter(|entry| entry.kind == HighlightKind::Item)
            .map(|entry| entry.id.as_str())
            .collect();
        let items = match self.items(&item_ids) {
            Err(PlatformError::NotFound | PlatformError::Refused(_)) => Vec::new(),
            other => other?,
        };
        let mut best_sellers = Vec::new();
        for entry in &highlights.content {
            let resolved = match entry.kind {
                HighlightKind::Product => self.product(&entry.id),
                HighlightKind::UserProduct => self.user_product(&entry.id),
                HighlightKind::Item => items
                    .iter()
                    .find(|item| item.id == entry.id)
                    .cloned()
                    .ok_or(PlatformError::NotFound),
                HighlightKind::Other => continue,
            };
            match resolved {
                Ok(best_seller) => best_sellers.push(BestSeller {
                    position: entry.position,
                    ..best_seller
                }),
                Err(PlatformError::NotFound | PlatformError::Refused(_)) => {}
                Err(error) => return Err(error),
            }
        }
        Ok(best_sellers)
    }

    fn search(&self, query: &str) -> Result<Vec<CatalogMatch>, PlatformError> {
        let found: ProductSearch = self.get(
            "/products/search",
            &[
                ("status", "active"),
                ("site_id", SITE),
                ("q", query),
                ("limit", &SEARCH_LIMIT.to_string()),
            ],
        )?;
        Ok(found
            .results
            .into_iter()
            .map(|product| CatalogMatch {
                id: product.id,
                name: product.name,
            })
            .collect())
    }

    fn competition(&self, product: &str) -> Result<Competition, PlatformError> {
        let items: ProductItems = self.get(
            &format!("/products/{product}/items"),
            &[("limit", &COMPETITORS_PAGE.to_string())],
        )?;
        let category = items
            .results
            .iter()
            .find_map(|item| item.category_id.clone());
        let prices = items
            .results
            .iter()
            .filter_map(|item| money(&item.price, &item.currency_id))
            .collect::<Vec<Money>>();
        Ok(Competition {
            sellers: items.paging.total.max(items.results.len() as u32),
            prices,
            category,
        })
    }

    fn root_category(&self, category: &str) -> Result<DemandCategory, PlatformError> {
        let node = self.category(category)?;
        Ok(node.path.into_iter().next().unwrap_or(node.category))
    }

    fn sale_fee(
        &self,
        category: &str,
        price: Money,
        listing: ListingType,
    ) -> Result<Money, PlatformError> {
        let found = self.listing_price(category, price, listing)?;
        money(&found.sale_fee_amount, &found.currency_id).ok_or(PlatformError::NotFound)
    }
}

/// An amount as JSON, rounded to its minor unit as the channel takes it.
fn number(money: Money) -> String {
    money.rounded().amount().to_string()
}

/// A JSON string.
fn text(value: &str) -> String {
    serde_json::Value::String(value.to_owned()).to_string()
}

fn read_json<T: DeserializeOwned>(
    response: ureq::http::Response<ureq::Body>,
) -> Result<T, PlatformError> {
    crate::answers::read_json(response, "Mercado Livre")
}

/// Whether to ask for `path` again after what `sent` came to.
fn attempt(
    sent: Result<ureq::http::Response<ureq::Body>, ureq::Error>,
    path: &str,
    repeats: Repeats,
) -> Attempt<ureq::http::Response<ureq::Body>> {
    match sent {
        Err(error) => {
            let error = PlatformError::Failed(error.to_string());
            match repeats {
                Repeats::Freely => Attempt::Again(error),
                Repeats::AfterLimit | Repeats::Never => Attempt::Done(Err(error)),
            }
        }
        Ok(response) => match response.status().as_u16() {
            429 if repeats != Repeats::Never => Attempt::Again(PlatformError::RateLimited),
            500..=599 if repeats == Repeats::Freely => Attempt::Again(failed(response, path)),
            _ => Attempt::Done(Ok(response)),
        },
    }
}

/// What an unsuccessful answer to a request for `path` means.
fn failed(response: ureq::http::Response<ureq::Body>, path: &str) -> PlatformError {
    match response.status().as_u16() {
        // 412 is how the price automation turns an item or a request down.
        400 | 403 | 412 => PlatformError::Refused(refusal(response)),
        404 => PlatformError::NotFound,
        429 => PlatformError::RateLimited,
        status => PlatformError::Failed(format!("Mercado Livre answered {status} for {path}")),
    }
}

/// Mercado Livre's own word for a refusal, when it gives one: the causes
/// it lists or, without them, its message.
fn refusal(response: ureq::http::Response<ureq::Body>) -> String {
    read_json::<answers::ErrorAnswer>(response)
        .ok()
        .and_then(|answer| {
            let causes: Vec<String> = answer
                .cause
                .into_iter()
                .filter_map(|cause| cause.message)
                .collect();
            if causes.is_empty() {
                answer.message.or(answer.error)
            } else {
                Some(causes.join("; "))
            }
        })
        .unwrap_or_else(|| NO_REASON.into())
}
