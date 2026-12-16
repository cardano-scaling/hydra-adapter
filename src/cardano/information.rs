//! Cardano output filters, protocol parameters and their existing wire presentation.
use super::{AssetBalances, AssetError, AssetId};
use super::{Utxo, Value};
use crate::{QueryError, assets::BalanceError};
use pallas_addresses::Address;
use serde::Serialize;
use serde_json::Value as Json;

/// Validated filters. An asset is a 28-byte policy hash, '.', then a hex name.
#[derive(Debug, Default)]
pub struct UtxoFilter {
    address: Option<Vec<u8>>,
    asset: Option<AssetId>,
}
impl UtxoFilter {
    pub fn new(address: Option<&str>, asset: Option<&str>) -> Result<Self, QueryError> {
        let address = address
            .map(|text| {
                let address: Address = text
                    .parse()
                    .map_err(|_| QueryError::InvalidQuery("invalid output address".into()))?;
                if matches!(address, Address::Stake(_)) {
                    return Err(QueryError::InvalidQuery(
                        "reward addresses cannot hold outputs".into(),
                    ));
                }
                Ok(address.to_vec())
            })
            .transpose()?;
        let asset = asset
            .map(|text| {
                let (policy, name) = text.split_once('.').ok_or_else(|| {
                    QueryError::InvalidQuery("asset must be policyHex.nameHex".into())
                })?;
                let policy = hex::decode(policy)
                    .map_err(|_| QueryError::InvalidQuery("invalid policy hex".into()))?;
                let name = hex::decode(name)
                    .map_err(|_| QueryError::InvalidQuery("invalid asset-name hex".into()))?;
                if policy.len() != 28 || name.len() > 32 {
                    return Err(QueryError::InvalidQuery(
                        "policy must be 28 bytes and asset name at most 32 bytes".into(),
                    ));
                }
                AssetId::new(&policy, &name)
                    .map_err(|_| QueryError::InvalidQuery("invalid asset identity".into()))
            })
            .transpose()?;
        Ok(Self { address, asset })
    }

    fn matches_address(&self, address: &[u8]) -> bool {
        self.address
            .as_ref()
            .is_none_or(|expected| expected == address)
    }

    fn matches_value(&self, value: &Value) -> bool {
        self.asset.as_ref().is_none_or(|expected| {
            let Value::Multiasset(_, policies) = value else {
                return false;
            };
            policies.iter().any(|(policy, names)| {
                policy.as_ref() == expected.policy()
                    && names
                        .iter()
                        .any(|(name, _)| name.as_slice() == expected.name())
            })
        })
    }
}
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AssetAmount {
    pub policy_id: String,
    pub asset_name: String,
    pub quantity: String,
}
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OutputInformation {
    pub tx_in: String,
    pub address: String,
    pub lovelace: String,
    pub assets: Vec<AssetAmount>,
    pub datum: Json,
    pub datum_hash: Json,
    pub inline_datum: Json,
    pub inline_datum_cbor: Json,
    pub inline_datum_hash: Json,
    pub reference_script: Json,
}
#[derive(Debug, Serialize)]
pub struct UtxoInformation {
    pub utxos: Vec<OutputInformation>,
}
/// A fully validated snapshot with its original supplemental output metadata.
pub struct Snapshot {
    outputs: Utxo,
    wire: Json,
}

impl Snapshot {
    pub(super) fn decode(json: Json) -> Result<Self, QueryError> {
        let outputs = validated_snapshot(&json)?;
        Ok(Self {
            outputs,
            wire: json,
        })
    }

    pub(super) fn information(self, filter: &UtxoFilter) -> Result<UtxoInformation, QueryError> {
        let Self {
            outputs: typed,
            wire: json,
        } = self;
        let wire = json
            .as_object()
            .ok_or_else(|| QueryError::InvalidResponse("expected a UTxO map".into()))?;
        let mut utxos = Vec::new();
        for (key, raw) in wire {
            let input = key
                .as_str()
                .try_into()
                .map_err(|e: crate::TxInParseError| QueryError::InvalidResponse(e.to_string()))?;
            let output = &typed[&input].output;
            let address = Address::from_bytes(output.address.as_slice())
                .map_err(|e| QueryError::InvalidResponse(e.to_string()))?;
            if !filter.matches_address(output.address.as_slice())
                || !filter.matches_value(&output.value)
            {
                continue;
            }
            let lovelace = match &output.value {
                Value::Coin(coin) | Value::Multiasset(coin, _) => *coin,
            };
            let assets = render_asset_balances(value_balances(&output.value)?);
            utxos.push(OutputInformation {
                tx_in: key.clone(),
                address: address.to_string(),
                lovelace: lovelace.to_string(),
                assets,
                datum: exact_numbers(raw.get("datum").cloned().unwrap_or(Json::Null)),
                datum_hash: raw.get("datumhash").cloned().unwrap_or(Json::Null),
                inline_datum: exact_numbers(raw.get("inlineDatum").cloned().unwrap_or(Json::Null)),
                inline_datum_cbor: raw.get("inlineDatumRaw").cloned().unwrap_or(Json::Null),
                inline_datum_hash: raw.get("inlineDatumhash").cloned().unwrap_or(Json::Null),
                reference_script: raw.get("referenceScript").cloned().unwrap_or(Json::Null),
            });
        }
        Ok(UtxoInformation { utxos })
    }
}

fn value_balances(value: &Value) -> Result<AssetBalances, QueryError> {
    let Value::Multiasset(_, policies) = value else {
        return Ok(AssetBalances::default());
    };
    let entries = policies
        .iter()
        .flat_map(|(policy, names)| {
            names
                .iter()
                .map(move |(name, quantity)| (policy, name, quantity))
        })
        .map(|(policy, name, quantity)| {
            let asset = AssetId::new(policy.as_ref(), name.as_slice())?;
            Ok((asset, u128::from(u64::from(quantity))))
        })
        .collect::<Result<Vec<_>, AssetError>>()
        .map_err(invalid_asset)?;
    AssetBalances::from_entries(entries).map_err(invalid_balance)
}

fn snapshot_asset_balances(json: Json, filter: &UtxoFilter) -> Result<AssetBalances, QueryError> {
    let outputs = validated_snapshot(&json)?;
    let mut entries = Vec::new();
    for item in outputs.into_values() {
        if !filter.matches_address(item.output.address.as_slice())
            || !filter.matches_value(&item.output.value)
        {
            continue;
        }
        entries.extend(value_balances(&item.output.value)?.into_entries());
    }
    AssetBalances::from_entries(entries).map_err(invalid_balance)
}

fn render_asset_balances(balances: AssetBalances) -> Vec<AssetAmount> {
    balances
        .into_entries()
        .map(|(asset, quantity)| AssetAmount {
            policy_id: hex::encode(asset.policy()),
            asset_name: hex::encode(asset.name()),
            quantity: quantity.to_string(),
        })
        .collect()
}

fn invalid_balance(_: BalanceError) -> QueryError {
    QueryError::InvalidResponse("asset quantity overflow".into())
}

fn invalid_asset(error: AssetError) -> QueryError {
    QueryError::InvalidResponse(
        match error {
            AssetError::InvalidPolicyLength => "invalid asset policy length",
            AssetError::InvalidNameLength => "invalid asset name length",
        }
        .into(),
    )
}

pub(super) fn validated_snapshot(json: &Json) -> Result<Utxo, QueryError> {
    // Validate the entire response before filtering; malformed data is never hidden.
    let typed: Utxo = serde_json::from_value(json.clone()).map_err(invalid)?;
    let wire = json
        .as_object()
        .ok_or_else(|| QueryError::InvalidResponse("expected a UTxO map".into()))?;
    if typed.len() != wire.len() {
        return Err(QueryError::InvalidResponse(
            "duplicate transaction input aliases".into(),
        ));
    }
    Ok(typed)
}

/// The full parameter object, with every JSON number represented as a string.
#[derive(Debug, Serialize)]
pub struct ProtocolParameters {
    pub parameters: Json,
}
impl ProtocolParameters {
    pub(crate) fn decode(json: Json) -> Result<Self, QueryError> {
        let object = json.as_object().ok_or_else(|| {
            QueryError::InvalidResponse("expected protocol parameter object".into())
        })?;
        for key in [
            "txFeePerByte",
            "txFeeFixed",
            "maxTxSize",
            "utxoCostPerByte",
            "maxValueSize",
            "collateralPercentage",
            "maxCollateralInputs",
        ] {
            if object.get(key).is_none_or(|v| v.as_u64().is_none()) {
                return Err(QueryError::InvalidResponse(format!(
                    "missing/invalid {key}"
                )));
            }
        }
        for (key, fields) in [
            ("protocolVersion", &["major", "minor"][..]),
            ("maxTxExecutionUnits", &["memory", "steps"][..]),
        ] {
            for field in fields {
                if json
                    .get(key)
                    .and_then(|x| x.get(field))
                    .is_none_or(|v| v.as_u64().is_none())
                {
                    return Err(QueryError::InvalidResponse(format!(
                        "missing/invalid {key}.{field}"
                    )));
                }
            }
        }
        for field in ["priceMemory", "priceSteps"] {
            if !json
                .get("executionUnitPrices")
                .and_then(|x| x.get(field))
                .is_some_and(|value| value.is_number() && !value.to_string().starts_with('-'))
            {
                return Err(QueryError::InvalidResponse(format!(
                    "missing/invalid executionUnitPrices.{field}"
                )));
            }
        }
        let models = json
            .get("costModels")
            .and_then(Json::as_object)
            .ok_or_else(|| QueryError::InvalidResponse("missing costModels".into()))?;
        if models.is_empty()
            || models.values().any(|v| {
                v.as_array()
                    .is_none_or(|a| a.is_empty() || a.iter().any(|x| x.as_i64().is_none()))
            })
        {
            return Err(QueryError::InvalidResponse("invalid cost models".into()));
        }
        Ok(Self {
            parameters: exact_numbers(json),
        })
    }
}
fn invalid(error: serde_json::Error) -> QueryError {
    QueryError::InvalidResponse(error.to_string())
}
fn exact_numbers(json: Json) -> Json {
    match json {
        Json::Number(n) => Json::String(n.to_string()),
        Json::Array(items) => Json::Array(items.into_iter().map(exact_numbers).collect()),
        Json::Object(items) => Json::Object(
            items
                .into_iter()
                .map(|(k, v)| (k, exact_numbers(v)))
                .collect(),
        ),
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const OWNER: &str = "addr_test1qzmhcdm7kem22gfvpfarhkl3wlyvs7yhdq7540n7rmt740g04uj2h7takplez6v84djvjdxrj5ujq9lmz2pl5layp2jsgll8na";
    const OTHER: &str = "addr_test1yrg0h9r48kll4c97rnvsrnxva5jewvvjy25t0rsfana27l4k5tl0asswrudpvy903ywnuhd2k527q2h3d4n8wr7k4k9s9k0l23";

    #[test]
    fn snapshot_balances_sum_matching_outputs_by_exact_asset_identity() {
        let first_policy = "11".repeat(28);
        let second_policy = "22".repeat(28);
        let snapshot = serde_json::json!({
            format!("{}#0", "aa".repeat(32)): {
                "address": OWNER,
                "value": {"lovelace": 1, &first_policy: {"": u64::MAX, "00ff": 5}}
            },
            format!("{}#1", "aa".repeat(32)): {
                "address": OWNER,
                "value": {"lovelace": 1, &first_policy: {"": 1, "00ff": 7}}
            },
            format!("{}#2", "aa".repeat(32)): {
                "address": OWNER,
                "value": {"lovelace": 1, &second_policy: {"00ff": 4}}
            },
            format!("{}#3", "aa".repeat(32)): {
                "address": OTHER,
                "value": {"lovelace": 1, &first_policy: {"00ff": 999}}
            }
        });
        let filter = UtxoFilter::new(Some(OWNER), None).unwrap();
        let entries = snapshot_asset_balances(snapshot.clone(), &filter)
            .unwrap()
            .into_entries()
            .collect::<Vec<_>>();

        assert_eq!(
            entries,
            vec![
                (
                    AssetId::new(&[0x11; 28], &[]).unwrap(),
                    u128::from(u64::MAX) + 1
                ),
                (AssetId::new(&[0x11; 28], &[0, 255]).unwrap(), 12),
                (AssetId::new(&[0x22; 28], &[0, 255]).unwrap(), 4),
            ]
        );

        // An asset filter selects whole outputs, like the existing UTxO query.
        let filter = UtxoFilter::new(Some(OWNER), Some(&format!("{second_policy}.00ff"))).unwrap();
        let entries = snapshot_asset_balances(snapshot, &filter)
            .unwrap()
            .into_entries()
            .collect::<Vec<_>>();
        assert_eq!(
            entries,
            vec![(AssetId::new(&[0x22; 28], &[0, 255]).unwrap(), 4)]
        );
    }

    #[test]
    fn snapshot_balances_are_empty_for_no_matching_native_assets() {
        let filter = UtxoFilter::new(Some(OWNER), None).unwrap();
        for snapshot in [
            serde_json::json!({}),
            serde_json::json!({
                format!("{}#0", "aa".repeat(32)): {
                    "address": OWNER, "value": {"lovelace": 5000000}
                }
            }),
            serde_json::json!({
                format!("{}#0", "aa".repeat(32)): {
                    "address": OTHER, "value": {"lovelace": 1, "11".repeat(28): {"": 7}}
                }
            }),
        ] {
            assert_eq!(
                snapshot_asset_balances(snapshot, &filter)
                    .unwrap()
                    .into_entries()
                    .count(),
                0
            );
        }
    }

    #[test]
    fn snapshot_balances_reject_malformed_outputs_even_outside_the_filter() {
        let filter = UtxoFilter::new(Some(OWNER), None).unwrap();
        for quantity in [
            serde_json::json!(-1),
            serde_json::json!(0),
            serde_json::json!(1.5),
            serde_json::json!("invalid"),
        ] {
            let snapshot = serde_json::json!({
                format!("{}#0", "aa".repeat(32)): {
                    "address": OTHER,
                    "value": {"lovelace": 1, "11".repeat(28): {"": quantity}}
                }
            });
            assert!(matches!(
                snapshot_asset_balances(snapshot, &filter),
                Err(QueryError::InvalidResponse(_))
            ));
        }
    }

    #[test]
    fn snapshot_balances_reject_duplicate_transaction_input_aliases() {
        let output = serde_json::json!({
            "address": OWNER, "value": {"lovelace": 1, "11".repeat(28): {"": 7}}
        });
        let snapshot = serde_json::json!({
            format!("{}#0", "aa".repeat(32)): output.clone(),
            format!("{}#0", "AA".repeat(32)): output,
        });
        let filter = UtxoFilter::new(Some(OWNER), None).unwrap();

        assert!(matches!(
            snapshot_asset_balances(snapshot, &filter),
            Err(QueryError::InvalidResponse(message)) if message == "duplicate transaction input aliases"
        ));
    }

    // Exercise the same fixture cases against typed balance rules. Decimal/hex
    // parsing here constructs test inputs; live queries aggregate ledger values.
    trait FixtureBalances {
        fn asset_balances(&self) -> Result<Vec<AssetAmount>, QueryError>;
    }

    impl FixtureBalances for UtxoInformation {
        fn asset_balances(&self) -> Result<Vec<AssetAmount>, QueryError> {
            let entries = self
                .utxos
                .iter()
                .flat_map(|output| &output.assets)
                .map(|asset| {
                    let policy = hex::decode(&asset.policy_id)
                        .map_err(|_| QueryError::InvalidResponse("invalid asset policy".into()))?;
                    let name = hex::decode(&asset.asset_name)
                        .map_err(|_| QueryError::InvalidResponse("invalid asset name".into()))?;
                    let identity = AssetId::new(&policy, &name).map_err(invalid_asset)?;
                    let quantity = asset.quantity.parse().map_err(|_| {
                        QueryError::InvalidResponse("invalid asset quantity".into())
                    })?;
                    Ok((identity, quantity))
                })
                .collect::<Result<Vec<_>, QueryError>>()?;
            let balances = AssetBalances::from_entries(entries).map_err(invalid_balance)?;
            Ok(render_asset_balances(balances))
        }
    }

    fn output(assets: &[(&str, &str, &str)]) -> OutputInformation {
        OutputInformation {
            tx_in: String::new(),
            address: String::new(),
            lovelace: "5000000".into(),
            assets: assets
                .iter()
                .map(|(policy, name, quantity)| AssetAmount {
                    policy_id: (*policy).into(),
                    asset_name: (*name).into(),
                    quantity: (*quantity).into(),
                })
                .collect(),
            datum: Json::Null,
            datum_hash: Json::Null,
            inline_datum: Json::Null,
            inline_datum_cbor: Json::Null,
            inline_datum_hash: Json::Null,
            reference_script: Json::Null,
        }
    }

    #[test]
    fn asset_balances_combine_outputs_and_preserve_distinct_identities() {
        let first_policy = "11".repeat(28);
        let second_policy = "22".repeat(28);
        let holdings = UtxoInformation {
            utxos: vec![
                output(&[
                    (&second_policy, "01", "7"),
                    (&first_policy, "02", "3"),
                    (&first_policy, "01", "10"),
                ]),
                output(&[(&first_policy, "01", "15")]),
            ],
        };

        let balances = holdings.asset_balances().unwrap();
        let actual: Vec<_> = balances
            .iter()
            .map(|asset| {
                (
                    asset.policy_id.as_str(),
                    asset.asset_name.as_str(),
                    asset.quantity.as_str(),
                )
            })
            .collect();
        assert_eq!(
            actual,
            vec![
                (first_policy.as_str(), "01", "25"),
                (first_policy.as_str(), "02", "3"),
                (second_policy.as_str(), "01", "7"),
            ]
        );
    }

    #[test]
    fn asset_balances_are_empty_for_no_outputs_or_ada_only() {
        for utxos in [vec![], vec![output(&[])]] {
            assert!(
                UtxoInformation { utxos }
                    .asset_balances()
                    .unwrap()
                    .is_empty()
            );
        }
    }

    #[test]
    fn asset_balances_preserve_totals_larger_than_u64() {
        let policy = "11".repeat(28);
        let holdings = UtxoInformation {
            utxos: vec![
                output(&[(&policy, "", "18446744073709551615")]),
                output(&[(&policy, "", "1")]),
            ],
        };

        assert_eq!(
            holdings.asset_balances().unwrap()[0].quantity,
            "18446744073709551616"
        );
    }

    #[test]
    fn asset_balances_reject_invalid_quantities() {
        let policy = "11".repeat(28);
        for quantity in ["", "not-a-number", "-1", "1.5"] {
            let holdings = UtxoInformation {
                utxos: vec![output(&[(&policy, "01", quantity)])],
            };

            assert!(matches!(
                holdings.asset_balances(),
                Err(QueryError::InvalidResponse(_))
            ));
        }
    }

    #[test]
    fn asset_balances_reject_overflow() {
        let policy = "11".repeat(28);
        let maximum = u128::MAX.to_string();
        let holdings = UtxoInformation {
            utxos: vec![
                output(&[(&policy, "01", &maximum)]),
                output(&[(&policy, "01", "1")]),
            ],
        };

        assert!(matches!(
            holdings.asset_balances(),
            Err(QueryError::InvalidResponse(_))
        ));
    }

    #[test]
    fn ledger_balance_query_filters_addresses_and_keeps_exact_large_totals() {
        let owner = "addr_test1qzmhcdm7kem22gfvpfarhkl3wlyvs7yhdq7540n7rmt740g04uj2h7takplez6v84djvjdxrj5ujq9lmz2pl5layp2jsgll8na";
        let other = "addr_test1yrg0h9r48kll4c97rnvsrnxva5jewvvjy25t0rsfana27l4k5tl0asswrudpvy903ywnuhd2k527q2h3d4n8wr7k4k9s9k0l23";
        let policy = "11".repeat(28);
        let snapshot = serde_json::json!({
            format!("{}#0", "aa".repeat(32)): {"address":owner, "value":{"lovelace":1, &policy:{"":u64::MAX}}},
            format!("{}#1", "aa".repeat(32)): {"address":owner, "value":{"lovelace":1, &policy:{"":1}}},
            format!("{}#2", "aa".repeat(32)): {"address":other, "value":{"lovelace":1, &policy:{"":7}}},
        });
        let holdings = Snapshot::decode(snapshot)
            .and_then(|snapshot| snapshot.information(&UtxoFilter::new(Some(owner), None).unwrap()))
            .unwrap();
        let balances = holdings.asset_balances().unwrap();
        assert_eq!(
            serde_json::to_value(balances).unwrap(),
            serde_json::json!([
                {"policyId":policy,"assetName":"","quantity":"18446744073709551616"}
            ])
        );
    }

    #[test]
    fn ledger_balance_query_rejects_malformed_outputs_before_filtering() {
        let owner = "addr_test1qzmhcdm7kem22gfvpfarhkl3wlyvs7yhdq7540n7rmt740g04uj2h7takplez6v84djvjdxrj5ujq9lmz2pl5layp2jsgll8na";
        let other = "addr_test1yrg0h9r48kll4c97rnvsrnxva5jewvvjy25t0rsfana27l4k5tl0asswrudpvy903ywnuhd2k527q2h3d4n8wr7k4k9s9k0l23";
        let policy = "11".repeat(28);
        for quantity in [
            serde_json::json!(-1),
            serde_json::json!(1.5),
            serde_json::json!("invalid"),
        ] {
            let snapshot = serde_json::json!({
                format!("{}#0", "aa".repeat(32)): {"address":owner, "value":{"lovelace":1, &policy:{"01":1}}},
                format!("{}#1", "aa".repeat(32)): {"address":other, "value":{"lovelace":1, &policy:{"01":quantity}}},
            });
            assert!(matches!(
                Snapshot::decode(snapshot)
                    .and_then(|snapshot| snapshot
                        .information(&UtxoFilter::new(Some(owner), None).unwrap())),
                Err(QueryError::InvalidResponse(_))
            ));
        }
    }
}
