use hydra_adapter::{DatumOption, LedgerTxOut, ScriptRef, ServerMessage, TxIn, TxOut, Utxo, Value};
use pallas_addresses::Address;
use pallas_codec::minicbor;
use pallas_primitives::TransactionInput;
use serde_json::{Value as Json, json};

fn fixture() -> Json {
    serde_json::from_str(include_str!("fixtures/utxo.json")).unwrap()
}

fn plain_output() -> Json {
    fixture()
        .as_object()
        .unwrap()
        .values()
        .find(|output| {
            output["value"].as_object().unwrap().len() == 1
                && output["referenceScript"].is_null()
                && output["inlineDatumRaw"].is_null()
                && output["datumhash"].is_null()
        })
        .unwrap()
        .clone()
}

#[test]
fn decodes_hydra_outputs_without_losing_assets_or_cbor() {
    let raw = fixture();
    let utxo: Utxo = serde_json::from_value(raw.clone()).unwrap();
    assert_eq!(utxo.len(), 5);
    let mut inline = 0;
    let mut hashed = 0;
    let mut native = 0;
    let mut plutus = 0;
    for (key, original) in raw.as_object().unwrap() {
        let input = TxIn::try_from(key.as_str()).unwrap();
        let output = &utxo[&input].output;
        let address: Address = original["address"].as_str().unwrap().parse().unwrap();
        assert_eq!(output.address.as_slice(), address.to_vec());
        let coin = original["value"]["lovelace"].as_u64().unwrap();
        match &output.value {
            Value::Coin(actual) => {
                assert_eq!(*actual, coin);
                assert_eq!(original["value"].as_object().unwrap().len(), 1);
            }
            Value::Multiasset(actual, policies) => {
                assert_eq!(*actual, coin);
                assert_eq!(
                    policies.len() + 1,
                    original["value"].as_object().unwrap().len()
                );
                for (policy, assets) in policies {
                    let expected = &original["value"][policy.to_string()];
                    assert_eq!(assets.len(), expected.as_object().unwrap().len());
                    for (name, quantity) in assets {
                        assert_eq!(
                            u64::from(*quantity),
                            expected[hex::encode(name.as_slice())].as_u64().unwrap()
                        );
                    }
                }
            }
        }
        if let Some(datum) = &output.datum_option {
            match &**datum {
                DatumOption::Hash(hash) => {
                    assert_eq!(hash.to_string(), original["datumhash"]);
                    hashed += 1;
                }
                DatumOption::Data(data) => {
                    assert_eq!(hex::encode(data.0.raw_cbor()), original["inlineDatumRaw"]);
                    inline += 1;
                }
            }
        }
        if let Some(script) = &output.script_ref {
            let expected = hex::decode(
                original["referenceScript"]["script"]["cborHex"]
                    .as_str()
                    .unwrap(),
            )
            .unwrap();
            match &script.0 {
                ScriptRef::NativeScript(script) => {
                    assert_eq!(script.raw_cbor(), expected);
                    native += 1;
                }
                ScriptRef::PlutusV3Script(script) => {
                    assert_eq!(minicbor::to_vec(script).unwrap(), expected);
                    plutus += 1;
                }
                other => panic!("unexpected fixture script: {other:?}"),
            }
        }
        // The adapted output can be consumed by Pallas's ledger CBOR codec.
        let cbor = minicbor::to_vec(output).unwrap();
        let decoded: LedgerTxOut<'_> = minicbor::decode(&cbor).unwrap();
        assert_eq!(decoded.address, output.address);
        assert_eq!(decoded.value, output.value);
        assert_eq!(minicbor::to_vec(decoded).unwrap(), cbor);
    }
    assert_eq!((inline, hashed, native, plutus), (1, 1, 1, 1));
}

#[test]
fn greeting_distinguishes_missing_null_empty_and_populated_utxo() {
    let base = json!({"tag":"Greetings", "headStatus":"Open", "hydraNodeVersion":"2.5.0"});
    let ServerMessage::Greetings { snapshot_utxo, .. } =
        serde_json::from_value(base.clone()).unwrap()
    else {
        panic!("Expected Greetings message")
    };
    assert!(snapshot_utxo.is_none());
    for (value, expected) in [
        (Json::Null, None),
        (json!({}), Some(0)),
        (fixture(), Some(5)),
    ] {
        let mut greeting = base.clone();
        greeting["snapshotUtxo"] = value;
        let ServerMessage::Greetings { snapshot_utxo, .. } =
            serde_json::from_value(greeting).unwrap()
        else {
            panic!("Expected Greetings message")
        };
        assert_eq!(snapshot_utxo.map(|utxo| utxo.len()), expected);
    }
}

#[test]
fn converts_transaction_inputs_to_pallas_and_checks_index_range() {
    let key = format!("{}#65535", "ab".repeat(32));
    let input = TxIn::try_from(key.as_str()).unwrap();
    let mut ledger: TransactionInput = input.into();
    assert_eq!(ledger.transaction_id.as_ref(), &[0xab; 32]);
    assert_eq!(TxIn::try_from(ledger.clone()).unwrap(), input);
    ledger.index = 65536;
    assert!(TxIn::try_from(ledger).is_err());
}

#[test]
fn rejects_invalid_utxo_keys() {
    for key in [
        "bad#0".to_owned(),
        format!("{}#0", "ab".repeat(31)),
        format!("{}#65536", "ab".repeat(32)),
    ] {
        assert!(serde_json::from_value::<Utxo>(json!({(key): plain_output()})).is_err());
    }
}

#[test]
fn rejects_invalid_assets_and_amounts() {
    let policy = "ab".repeat(28);
    for value in [
        json!({"lovelace": -1}),
        json!({"lovelace": 1.5}),
        json!({"lovelace": 1, "bad-policy": {"": 1}}),
        json!({"lovelace": 1, (policy.clone()): {"zz": 1}}),
        json!({"lovelace": 1, (policy.clone()): {("ab".repeat(33)): 1}}),
        json!({"lovelace": 1, (policy.clone()): {"": 0}}),
        json!({"lovelace": 1, (policy.clone()): {"": -1}}),
        json!({"lovelace": 1, (policy): {}}),
    ] {
        let mut output = plain_output();
        output["value"] = value.clone();
        assert!(
            serde_json::from_value::<TxOut>(output).is_err(),
            "accepted {value}"
        );
    }
}

#[test]
fn accepts_empty_and_binary_asset_names() {
    let mut output = plain_output();
    output["value"] = json!({"lovelace": 1, ("ab".repeat(28)): {"": 1, ("ff".repeat(32)): 2}});
    let decoded: TxOut = serde_json::from_value(output).unwrap();
    let Value::Multiasset(_, assets) = decoded.output.value else {
        panic!("missing assets")
    };
    assert_eq!(assets.values().next().unwrap().len(), 2);
}

#[test]
fn rejects_invalid_or_reward_addresses() {
    let reward = Address::from_bytes(&[0xe0; 29])
        .unwrap()
        .to_bech32()
        .unwrap();
    for address in ["invalid".to_owned(), reward] {
        let mut output = plain_output();
        output["address"] = json!(address);
        assert!(serde_json::from_value::<TxOut>(output).is_err());
    }
}

#[test]
fn rejects_incomplete_conflicting_or_malformed_inline_datums() {
    for fields in [
        json!({"inlineDatum": {"int": 0}}),
        json!({"inlineDatumRaw": "0000"}),
        json!({"inlineDatumRaw": "ff"}),
        json!({"inlineDatumRaw": "00", "inlineDatumhash": "ab".repeat(32)}),
        json!({"inlineDatumRaw": "00", "datumhash": "ab".repeat(32)}),
    ] {
        let mut output = plain_output();
        output
            .as_object_mut()
            .unwrap()
            .extend(fields.as_object().unwrap().clone());
        assert!(
            serde_json::from_value::<TxOut>(output).is_err(),
            "accepted {fields}"
        );
    }
}

#[test]
fn retains_supplemental_datum_json() {
    let mut output = plain_output();
    output["datumhash"] = json!("ab".repeat(32));
    output["datum"] = json!({"int": 42});
    let decoded: TxOut = serde_json::from_value(output).unwrap();
    assert_eq!(decoded.datum, Some(json!({"int": 42})));
}

#[test]
fn decodes_plutus_envelopes_and_rejects_bad_script_metadata() {
    for version in 1..=3 {
        let mut output = plain_output();
        output["referenceScript"] = json!({
            "scriptLanguage": format!("PlutusScriptLanguage PlutusScriptV{version}"),
            "script": {"type": format!("PlutusScriptV{version}"), "cborHex": "43010203"}
        });
        let decoded: TxOut = serde_json::from_value(output.clone()).unwrap();
        let script = decoded.output.script_ref.unwrap().0;
        assert!(matches!(
            (version, script),
            (1, ScriptRef::PlutusV1Script(_))
                | (2, ScriptRef::PlutusV2Script(_))
                | (3, ScriptRef::PlutusV3Script(_))
        ));
        for (field, value) in [
            ("type", "UnknownScript"),
            ("cborHex", "4301020300"),
            ("cborHex", "ff"),
        ] {
            let mut invalid = output.clone();
            invalid["referenceScript"]["script"][field] = json!(value);
            assert!(serde_json::from_value::<TxOut>(invalid).is_err());
        }
        output["referenceScript"]["scriptLanguage"] = json!("SimpleScriptLanguage");
        assert!(serde_json::from_value::<TxOut>(output).is_err());
    }
}
