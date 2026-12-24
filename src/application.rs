//! Application orchestration. Decisions are typed; transport rendering lives elsewhere.
use crate::{
    HeadInformation, HeadStateKind, HydraClient, QueryError, UtxoFilter,
    cardano::address::ParticipantAddress,
    conversation::{
        MenuDecision,
        reply::{L2Funds, MenuContent, MenuReply},
    },
    identity::{IdentityError, IdentitySessions, VerifiedParticipant},
    offer::OfferInventory,
    signing::{SigningSession, SigningStatus},
    trade_store::TradeStore,
    workflow::TradeId,
};
use std::sync::{Arc, Mutex};

#[derive(Clone)]
pub(crate) struct Application {
    client: HydraClient,
    signing: Option<SigningSession>,
    trades: Arc<Mutex<TradeStore>>,
    identities: IdentitySessions,
}

#[derive(Debug)]
pub(crate) enum ApplicationError {
    Identity(IdentityError),
    StoreUnavailable,
    SigningNotConfigured,
}

impl From<IdentityError> for ApplicationError {
    fn from(error: IdentityError) -> Self {
        Self::Identity(error)
    }
}

impl Application {
    pub(crate) fn new(
        client: HydraClient,
        signing: Option<SigningSession>,
        trades: Arc<Mutex<TradeStore>>,
        identities: IdentitySessions,
    ) -> Self {
        Self {
            client,
            signing,
            trades,
            identities,
        }
    }

    pub(crate) async fn head(&self) -> Result<HeadInformation, QueryError> {
        self.client.head().await
    }

    pub(crate) fn signing_status(&self) -> Result<SigningStatus, ApplicationError> {
        self.signing
            .as_ref()
            .map(SigningSession::status_view)
            .ok_or(ApplicationError::SigningNotConfigured)
    }

    pub(crate) async fn menu(
        &self,
        context: &str,
        credential: Option<&str>,
        input: Option<&str>,
    ) -> Result<MenuReply, ApplicationError> {
        let (decision, mut reply) = self.identities.resolve_menu(context, credential, input)?;
        match decision {
            MenuDecision::ShowMenu | MenuDecision::ConnectAddress => {}
            MenuDecision::ViewHeadStatus => {
                reply.content = Some(MenuContent::Head(self.head().await.into()));
            }
            MenuDecision::BrowseOffers => {
                reply.content = Some(MenuContent::Offers(offer_ids(&self.trades)?));
            }
            MenuDecision::ViewFunds => {
                let owner = self
                    .identities
                    .verified_participant(context, &reply.token)?;
                let result = self.funds(&owner.address).await;
                reply.content = Some(MenuContent::funds(owner.address, result));
            }
            MenuDecision::CreateOffer => {
                let load = self.identities.guard_inventory_load(context, &reply.token);
                let owner = self
                    .identities
                    .verified_participant(context, &reply.token)?;
                match self.offer_inventory(owner).await {
                    Ok(inventory) => reply.menu = load.finish(Some(inventory))?,
                    Err(error) => {
                        reply.menu = load.finish(None)?;
                        reply.content = Some(MenuContent::inventory_unavailable(error));
                    }
                }
            }
        }
        Ok(reply)
    }

    async fn funds(&self, address: &ParticipantAddress) -> Result<L2Funds, QueryError> {
        let head = self.open_head().await?;
        let filter = UtxoFilter::new(Some(&address.to_address()), None)?;
        let outputs = self.client.utxos(&filter).await?;
        Ok(L2Funds {
            head_id: head.head_id,
            utxos: outputs.utxos,
        })
    }

    async fn open_head(&self) -> Result<HeadInformation, QueryError> {
        let head = self.client.head().await?;
        if head.state != HeadStateKind::Open {
            return Err(QueryError::HeadNotOpen(format!("{:?}", head.state)));
        }
        Ok(head)
    }

    async fn offer_inventory(
        &self,
        owner: VerifiedParticipant,
    ) -> Result<OfferInventory, QueryError> {
        let head = self.open_head().await?;
        let head_id = head.head_id.ok_or_else(|| {
            QueryError::InvalidResponse("head is open but missing head_id".to_string())
        })?;
        let filter = UtxoFilter::new(Some(&owner.address.to_address()), None)?;
        let balances = self.client.asset_balances(&filter).await?;
        Ok(OfferInventory::new(owner, head_id, balances))
    }
}

fn offer_ids(trades: &Mutex<TradeStore>) -> Result<Vec<TradeId>, ApplicationError> {
    let trades = trades
        .lock()
        .map_err(|_| ApplicationError::StoreUnavailable)?;
    Ok(trades.offers().map(|trade| trade.id()).collect())
}

#[cfg(test)]
mod tests {
    use super::{Application, offer_ids};
    use crate::{
        HydraClient, HydraConfig, TradeStore,
        workflow::{ParticipantId, TradeRole, TradeState},
    };
    use std::sync::{Arc, Mutex};

    #[test]
    fn offer_ids_returns_owned_results_and_reflects_store_updates() {
        let store = Mutex::new(TradeStore::default());
        assert!(offer_ids(&store).unwrap().is_empty());
        let seller = ParticipantId::new();
        let id = store.lock().unwrap().create_trade(seller);

        let offered = offer_ids(&store).unwrap();
        assert_eq!(offered, vec![id]);
        assert_eq!(
            serde_json::to_value(&offered).unwrap(),
            serde_json::json!([id])
        );

        store.lock().unwrap().cancel(&id, seller).unwrap();

        assert!(offer_ids(&store).unwrap().is_empty());
        assert_eq!(offered, vec![id]);
        assert!(store.lock().unwrap().get(&id).is_some());
    }

    #[test]
    fn offer_ids_reports_a_poisoned_store_as_an_error() {
        let store = Mutex::new(TradeStore::default());
        let panic = std::panic::catch_unwind(|| {
            let _guard = store.lock().unwrap();
            panic!("simulate a panic while updating the store");
        });

        assert!(panic.is_err());
        assert!(store.is_poisoned());
        assert!(offer_ids(&store).is_err());
    }

    #[test]
    fn agents_share_existing_trades_and_recreation_preserves_changes() {
        let client = HydraClient::new(HydraConfig {
            node_url: "http://127.0.0.1:1".into(),
        })
        .unwrap();
        let seller = ParticipantId::new();
        let buyer = ParticipantId::new();
        let store = Arc::new(Mutex::new(TradeStore::default()));
        let id = store.lock().unwrap().create_trade(seller);
        let identities = crate::identity::IdentitySessions::new(
            &crate::config::ServiceEndpoint::parse("http://localhost:8080").unwrap(),
            crate::signing::SigningNetwork::Preview,
        );
        let first = Application::new(client.clone(), None, Arc::clone(&store), identities.clone());
        let second = Application::new(client.clone(), None, Arc::clone(&store), identities.clone());

        first
            .trades
            .lock()
            .unwrap()
            .accept_trade(&id, buyer)
            .unwrap();

        {
            let trades = second.trades.lock().unwrap();
            let trade = trades.get(&id).unwrap();
            assert_eq!(trade.state(), TradeState::Agreed);
            assert_eq!(trade.role_of(buyer), Some(TradeRole::Buyer));
        }
        drop(first);
        drop(second);

        let recreated = Application::new(client, None, Arc::clone(&store), identities);
        recreated
            .trades
            .lock()
            .unwrap()
            .cancel(&id, seller)
            .unwrap();
        assert_eq!(
            store.lock().unwrap().get(&id).unwrap().state(),
            TradeState::Cancelled
        );
    }
}
