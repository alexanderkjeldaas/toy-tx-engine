use rust_decimal::prelude::ToPrimitive;
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use std::{fmt, str::FromStr};
use thiserror::Error;

/// Validation failures for fixed-scale monetary amounts.
#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum AmountError {
    #[error("invalid decimal amount: {0}")]
    Invalid(String),
    #[error("amount has more than 4 fractional digits")]
    TooManyDecimals,
    #[error("amount must not be negative")]
    Negative,
    #[error("amount must be positive")]
    NotPositive,
    #[error("amount is too large")]
    TooLarge,
    #[error("amount overflow")]
    Overflow,
}

/// A non-negative decimal with at most four fractional digits.
///
/// It is serialized as an integer number of ten-thousandths so that compact
/// formats such as bincode can round-trip it without self-describing values.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "u64", into = "u64")]
pub struct Amount4(Decimal);

impl Amount4 {
    pub const ZERO: Self = Self(Decimal::ZERO);

    pub fn new(value: Decimal) -> Result<Self, AmountError> {
        if value.is_sign_negative() {
            return Err(AmountError::Negative);
        }
        if value.scale() > 4 {
            return Err(AmountError::TooManyDecimals);
        }
        if value
            .checked_mul(Decimal::from(10_000u64))
            .and_then(|scaled| scaled.to_u64())
            .is_none()
        {
            return Err(AmountError::TooLarge);
        }
        Ok(Self(value))
    }

    pub fn parse(input: &str) -> Result<Self, AmountError> {
        let input = input.trim();
        validate_decimal_text(input)?;
        let value: Decimal = input
            .parse()
            .map_err(|_| AmountError::Invalid(input.to_owned()))?;
        Self::new(value)
    }

    pub fn checked_add(self, rhs: Self) -> Option<Self> {
        self.0
            .checked_add(rhs.0)
            .and_then(|value| Self::new(value).ok())
    }

    pub fn checked_sub(self, rhs: Self) -> Option<Self> {
        self.0
            .checked_sub(rhs.0)
            .and_then(|value| Self::new(value).ok())
    }

    pub fn is_zero(self) -> bool {
        self.0.is_zero()
    }

    pub fn to_decimal(self) -> Decimal {
        self.0
    }

    /// Render with exactly four fractional digits.
    pub fn format4(self) -> String {
        let mut value = self.0;
        value.rescale(4);
        value.to_string()
    }

    /// Render without trailing zeroes for human-facing account output.
    pub fn format_output(self) -> String {
        self.0.normalize().to_string()
    }
}

impl TryFrom<Decimal> for Amount4 {
    type Error = AmountError;

    fn try_from(value: Decimal) -> Result<Self, Self::Error> {
        Self::new(value)
    }
}

impl TryFrom<u64> for Amount4 {
    type Error = AmountError;

    fn try_from(value: u64) -> Result<Self, Self::Error> {
        let ten_thousandths = Decimal::from(value) / Decimal::from(10_000u64);
        Self::new(ten_thousandths)
    }
}

impl From<Amount4> for u64 {
    fn from(value: Amount4) -> Self {
        (value.0 * Decimal::from(10_000u64))
            .to_u64()
            .expect("validated Amount4 must convert to ten-thousandths")
    }
}

impl From<Amount4> for Decimal {
    fn from(value: Amount4) -> Self {
        value.0
    }
}

impl fmt::Display for Amount4 {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.format4())
    }
}

impl FromStr for Amount4 {
    type Err = AmountError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Self::parse(s)
    }
}

/// A strictly positive decimal with at most four fractional digits.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "Amount4")]
pub struct PositiveAmount4(Amount4);

impl PositiveAmount4 {
    pub fn new(amount: Amount4) -> Result<Self, AmountError> {
        if amount.is_zero() {
            return Err(AmountError::NotPositive);
        }
        Ok(Self(amount))
    }

    pub fn parse(input: &str) -> Result<Self, AmountError> {
        Self::new(Amount4::parse(input)?)
    }

    pub fn get(self) -> Amount4 {
        self.0
    }

    pub fn to_decimal(self) -> Decimal {
        self.0.to_decimal()
    }
}

impl TryFrom<Amount4> for PositiveAmount4 {
    type Error = AmountError;

    fn try_from(value: Amount4) -> Result<Self, Self::Error> {
        Self::new(value)
    }
}

impl fmt::Display for PositiveAmount4 {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

impl FromStr for PositiveAmount4 {
    type Err = AmountError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Self::parse(s)
    }
}

fn validate_decimal_text(input: &str) -> Result<(), AmountError> {
    if input.is_empty() {
        return Err(AmountError::Invalid(input.to_owned()));
    }

    let mut seen_dot = false;
    let mut digits = 0usize;
    let mut fractional_digits = 0usize;

    for (index, byte) in input.bytes().enumerate() {
        match byte {
            b'0'..=b'9' => {
                digits += 1;
                if seen_dot {
                    fractional_digits += 1;
                }
            }
            b'.' if !seen_dot => seen_dot = true,
            b'+' if index == 0 => {}
            _ => return Err(AmountError::Invalid(input.to_owned())),
        }
    }

    if digits == 0 {
        return Err(AmountError::Invalid(input.to_owned()));
    }
    if fractional_digits > 4 {
        return Err(AmountError::TooManyDecimals);
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_and_renders_four_digits() {
        let amount = Amount4::parse("12.3").unwrap();
        assert_eq!(amount.to_string(), "12.3000");
        assert_eq!(Amount4::parse("0.0001").unwrap().to_string(), "0.0001");
        assert_eq!(Amount4::ZERO.to_string(), "0.0000");
    }

    #[test]
    fn rejects_bad_amounts() {
        assert!(Amount4::parse("-1").is_err());
        assert!(Amount4::parse("1.00001").is_err());
        assert!(Amount4::parse("1e3").is_err());
        assert!(Amount4::parse("").is_err());
        assert!(PositiveAmount4::parse("0").is_err());
        assert!(PositiveAmount4::parse("0.0000").is_err());
    }

    #[test]
    fn rejects_amounts_that_do_not_fit_u64_ten_thousandths() {
        assert_eq!(
            Amount4::parse("1844674407370955.1615").unwrap().to_string(),
            "1844674407370955.1615"
        );
        assert_eq!(
            Amount4::parse("1844674407370955.1616"),
            Err(AmountError::TooLarge)
        );
        assert_eq!(
            Amount4::parse("100000000000000000"),
            Err(AmountError::TooLarge)
        );
    }

    #[test]
    fn output_format_trims_trailing_zeroes() {
        assert_eq!(Amount4::parse("2.0000").unwrap().format_output(), "2");
        assert_eq!(Amount4::parse("1.5000").unwrap().format_output(), "1.5");
        assert_eq!(Amount4::ZERO.format_output(), "0");
    }

    #[test]
    fn checked_arithmetic() {
        let a = Amount4::parse("10.0000").unwrap();
        let b = Amount4::parse("3.5000").unwrap();
        assert_eq!(a.checked_add(b).unwrap().to_string(), "13.5000");
        assert_eq!(a.checked_sub(b).unwrap().to_string(), "6.5000");
        assert!(b.checked_sub(a).is_none());
    }
}

#[cfg(test)]
mod proptests;
