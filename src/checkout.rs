use serde::Serialize;
use serde_json::{Map, Value, json};

use crate::client::Byl;
use crate::data::CreatedCheckout;
use crate::data::fields::compact;
use crate::endpoints::PriceRef;
use crate::error::Result;

/// Builds a checkout's body, from [`Checkouts::builder`](crate::Checkouts::builder), and creates it.
#[derive(Clone, Debug)]
#[must_use = "a checkout builder does nothing until `create` is awaited"]
pub struct CheckoutBuilder {
    byl: Byl,
    attributes: Map<String, Value>,
    items: Vec<Value>,
    discounts: Vec<Value>,
    custom_fields: Vec<Value>,
}

/// How many of an item the payer may choose on the checkout page.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AdjustableQuantity {
    pub minimum: Option<u32>,
    pub maximum: Option<u32>,
}

impl AdjustableQuantity {
    fn to_value(self) -> Value {
        compact([
            ("enabled", json!(true)),
            ("minimum", json!(self.minimum)),
            ("maximum", json!(self.maximum)),
        ])
    }
}

/// A custom field's kind on the checkout page.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CustomFieldType {
    Text,
    Numeric,
    Dropdown,
}

impl CustomFieldType {
    fn as_str(self) -> &'static str {
        match self {
            CustomFieldType::Text => "text",
            CustomFieldType::Numeric => "numeric",
            CustomFieldType::Dropdown => "dropdown",
        }
    }
}

/// A question the checkout page asks the payer; [`Checkout::custom_field_value`](crate::data::Checkout::custom_field_value)
/// reads the answer by its key.
#[derive(Clone, Debug, PartialEq)]
pub struct CustomField {
    pub label: String,
    pub kind: CustomFieldType,
    /// Byl derives one from the label when it's `None`.
    pub key: Option<String>,
    pub optional: bool,
    /// A dropdown's choices: `(label, value)`, the value defaulting to the label.
    pub options: Vec<(String, Option<String>)>,
}

impl CustomField {
    pub fn text(label: impl Into<String>) -> Self {
        Self::new(label, CustomFieldType::Text)
    }

    pub fn numeric(label: impl Into<String>) -> Self {
        Self::new(label, CustomFieldType::Numeric)
    }

    pub fn dropdown<S: Into<String>>(label: impl Into<String>, options: impl IntoIterator<Item = S>) -> Self {
        Self {
            options: options.into_iter().map(|option| (option.into(), None)).collect(),
            ..Self::new(label, CustomFieldType::Dropdown)
        }
    }

    fn new(label: impl Into<String>, kind: CustomFieldType) -> Self {
        Self {
            label: label.into(),
            kind,
            key: None,
            optional: false,
            options: Vec::new(),
        }
    }

    pub fn key(mut self, key: impl Into<String>) -> Self {
        self.key = Some(key.into());
        self
    }

    pub fn optional(mut self) -> Self {
        self.optional = true;
        self
    }

    fn to_value(&self) -> Value {
        let mut field = compact([
            ("key", json!(self.key)),
            ("label", json!(self.label)),
            ("type", json!(self.kind.as_str())),
            ("optional", json!(self.optional)),
        ]);
        if !self.options.is_empty() {
            let options: Vec<Value> = self
                .options
                .iter()
                .map(|(label, value)| compact([("label", json!(label)), ("value", json!(value))]))
                .collect();
            field["dropdown"] = json!({ "options": options });
        }

        field
    }
}

impl CheckoutBuilder {
    pub(crate) fn new(byl: Byl) -> Self {
        Self {
            byl,
            attributes: Map::new(),
            items: Vec::new(),
            discounts: Vec::new(),
            custom_fields: Vec::new(),
        }
    }

    pub fn success_url(self, url: impl Into<String>) -> Self {
        self.with("success_url", url.into())
    }

    pub fn cancel_url(self, url: impl Into<String>) -> Self {
        self.with("cancel_url", url.into())
    }

    /// Adds a price by its id or lookup key (such as `starter_monthly`). A coupon for a product
    /// applies only to items added by price id.
    pub fn add_price(self, price: impl Into<PriceRef>, quantity: u32) -> Self {
        let (field, value) = price.into().parameter();
        let mut item = json!({ "quantity": quantity });
        item[field] = value;

        self.add_item(item, None)
    }

    /// [`add_price`](Self::add_price) whose quantity the payer may change.
    pub fn add_adjustable_price(
        self,
        price: impl Into<PriceRef>,
        quantity: u32,
        adjustable: AdjustableQuantity,
    ) -> Self {
        let (field, value) = price.into().parameter();
        let mut item = json!({ "quantity": quantity });
        item[field] = value;

        self.add_item(item, Some(adjustable))
    }

    /// Adds an item at a price that isn't in Byl, named here.
    pub fn add_price_data(
        self,
        unit_amount: f64,
        name: impl Into<String>,
        quantity: u32,
        client_reference_id: Option<&str>,
    ) -> Self {
        let item = json!({
            "price_data": {
                "unit_amount": unit_amount,
                "product_data": compact([
                    ("name", json!(name.into())),
                    ("client_reference_id", json!(client_reference_id)),
                ]),
            },
            "quantity": quantity,
        });

        self.add_item(item, None)
    }

    /// Adds an item's JSON as it is.
    pub fn add_item(mut self, mut item: Value, adjustable: Option<AdjustableQuantity>) -> Self {
        if let Some(adjustable) = adjustable {
            item["adjustable_quantity"] = adjustable.to_value();
        }
        self.items.push(item);
        self
    }

    /// A discount off the checkout's total.
    pub fn discount(mut self, amount: f64, description: impl Into<String>) -> Self {
        self.discounts
            .push(json!({ "amount": amount, "description": description.into() }));
        self
    }

    /// Shows a field for a promotion code.
    pub fn allow_promotion_codes(self, allow: bool) -> Self {
        self.with("allow_promotion_codes", allow)
    }

    /// Lets the payer enter the amount (a donation, a deposit). The checkout needs exactly one item
    /// with a quantity of 1; the suggested amounts (up to 6) must be within the limits.
    pub fn open_amount(self, min: Option<f64>, max: Option<f64>, preset_amounts: &[f64]) -> Self {
        self.with("open_amount", true)
            .with("min_amount", min)
            .with("max_amount", max)
            .with("preset_amounts", preset_amounts)
    }

    /// Asks the payer a question (up to 3).
    pub fn custom_field(mut self, field: CustomField) -> Self {
        self.custom_fields.push(field.to_value());
        self
    }

    pub fn collect_phone_number(self, collect: bool) -> Self {
        self.with("phone_number_collection", collect)
    }

    pub fn collect_delivery_address(self, collect: bool) -> Self {
        self.with("delivery_address_collection", collect)
    }

    /// The customer paying. A checkout for a recurring price needs one.
    pub fn customer(self, customer_id: i64) -> Self {
        self.with("customer_id", customer_id)
    }

    pub fn customer_email(self, email: impl Into<String>) -> Self {
        self.with("customer_email", email.into())
    }

    /// Your unique id for it, up to 48 characters.
    pub fn client_reference_id(self, client_reference_id: impl Into<String>) -> Self {
        self.with("client_reference_id", client_reference_id.into())
    }

    /// Renews this subscription (its own price) or switches its plan (another price: Byl credits
    /// the days left, and the checkout must be paid within 24 hours).
    pub fn subscription(self, subscription_id: i64) -> Self {
        self.with("subscription_id", subscription_id)
    }

    /// Any other field of the body.
    pub fn with(mut self, key: &str, value: impl Serialize) -> Self {
        self.attributes
            .insert(key.to_owned(), serde_json::to_value(value).unwrap_or(Value::Null));
        self
    }

    /// The JSON body, without empty fields.
    pub fn to_value(&self) -> Value {
        let mut body = self.attributes.clone();
        body.insert("items".into(), Value::Array(self.items.clone()));
        body.insert("discounts".into(), Value::Array(self.discounts.clone()));
        if !self.custom_fields.is_empty() {
            body.insert("custom_fields".into(), Value::Array(self.custom_fields.clone()));
        }
        body.retain(|_, value| !value.is_null() && value.as_array().is_none_or(|items| !items.is_empty()));

        Value::Object(body)
    }

    pub async fn create(self) -> Result<CreatedCheckout> {
        let body = self.to_value();

        self.byl.checkouts().create(body).await
    }
}

impl Serialize for CheckoutBuilder {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error> {
        self.to_value().serialize(serializer)
    }
}
