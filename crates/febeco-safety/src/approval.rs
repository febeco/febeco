//! Human approval tickets: single-use, expiring and bound to one exact action.

use std::collections::BTreeMap;
use std::time::{SystemTime, UNIX_EPOCH};

use febeco_contracts::context_vault::FirewallDecision;
use serde::{Deserialize, Serialize};

use crate::firewall::{ActionContext, FirewallVerdict, RiskCategory, RiskLevel};

pub const DEFAULT_TICKET_TTL_MS: i64 = 5 * 60 * 1000;
const MAX_TICKETS: usize = 1024;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalStatus {
    Pending,
    Approved,
    Denied,
    Expired,
    /// Approved and already used once.
    Consumed,
}

/// A request for a human decision. Contains masked data only.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ApprovalTicket {
    pub ticket_id: String,
    pub fingerprint: String,
    pub level: RiskLevel,
    pub categories: Vec<RiskCategory>,
    /// Masked, human-readable description for the approval prompt.
    pub summary: String,
    pub created_at_ms: i64,
    pub expires_at_ms: i64,
    pub status: ApprovalStatus,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub decided_at_ms: Option<i64>,
    /// Salted digest of the full action, including the exact text to be typed.
    #[serde(skip)]
    binding: u64,
}

impl ApprovalTicket {
    /// The `delegation_events.firewall_decision` this ticket resolves to, once decided.
    pub fn firewall_decision(&self) -> Option<FirewallDecision> {
        match self.status {
            ApprovalStatus::Approved | ApprovalStatus::Consumed => {
                Some(FirewallDecision::HumanApproved)
            }
            ApprovalStatus::Denied => Some(FirewallDecision::HumanDenied),
            ApprovalStatus::Pending | ApprovalStatus::Expired => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ApprovalError {
    #[error("action is blocked by the firewall and cannot be approved: {0}")]
    Blocked(String),
    #[error("approval ticket {0} not found")]
    NotFound(String),
    #[error("approval ticket {0} has expired")]
    Expired(String),
    #[error("approval ticket {0} was denied")]
    Denied(String),
    #[error("approval ticket {0} is still waiting for a human decision")]
    Pending(String),
    #[error("approval ticket {0} was already used")]
    AlreadyUsed(String),
    #[error("approval ticket {0} was issued for a different action")]
    Mismatch(String),
    #[error("approval ticket {0} was already decided")]
    AlreadyDecided(String),
}

/// Issues and checks approval tickets.
///
/// Flow: `classify` → [`ApprovalGate::request`] (agent) → [`ApprovalGate::approve`] or
/// [`ApprovalGate::deny`] (human UI, never the agent) → [`ApprovalGate::verify`] (executor,
/// right before running the action; consumes the ticket).
#[derive(Debug, Clone)]
pub struct ApprovalGate {
    tickets: BTreeMap<String, ApprovalTicket>,
    ttl_ms: i64,
    salt: u64,
    seq: u64,
}

impl Default for ApprovalGate {
    fn default() -> Self {
        Self::new(DEFAULT_TICKET_TTL_MS)
    }
}

fn mix(mut h: u64, bytes: &[u8]) -> u64 {
    for b in bytes.iter().chain(std::iter::once(&0x1f)) {
        h ^= u64::from(*b);
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

impl ApprovalGate {
    pub fn new(ttl_ms: i64) -> Self {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let local = 0u8;
        let addr = &local as *const u8 as usize as u64;
        let salt = mix(
            0xcbf2_9ce4_8422_2325,
            &[
                nanos.to_le_bytes().as_slice(),
                &std::process::id().to_le_bytes(),
                &addr.to_le_bytes(),
            ]
            .concat(),
        );
        Self {
            tickets: BTreeMap::new(),
            ttl_ms: ttl_ms.max(1),
            salt,
            seq: 0,
        }
    }

    pub fn ttl_ms(&self) -> i64 {
        self.ttl_ms
    }

    fn binding(&self, ctx: &ActionContext) -> u64 {
        let mut h = self.salt;
        for part in [
            ctx.url.as_deref(),
            ctx.action.as_deref(),
            ctx.target.as_deref(),
            ctx.text.as_deref(),
            ctx.field_type.as_deref(),
        ] {
            h = mix(h, part.unwrap_or("\u{0}").trim().as_bytes());
        }
        h
    }

    /// Opens a ticket for `verdict` at the current time. See [`Self::request_at`].
    pub fn request(
        &mut self,
        ctx: &ActionContext,
        verdict: &FirewallVerdict,
    ) -> Result<Option<ApprovalTicket>, ApprovalError> {
        self.request_at(ctx, verdict, now_ms())
    }

    /// `Ok(None)` for safe actions, a pending ticket for approval verdicts, and
    /// [`ApprovalError::Blocked`] for blocked ones.
    pub fn request_at(
        &mut self,
        ctx: &ActionContext,
        verdict: &FirewallVerdict,
        now_ms: i64,
    ) -> Result<Option<ApprovalTicket>, ApprovalError> {
        match verdict.level {
            RiskLevel::Safe => return Ok(None),
            RiskLevel::Block => return Err(ApprovalError::Blocked(verdict.summary())),
            RiskLevel::RequireApproval => {}
        }
        self.prune(now_ms);
        if self.tickets.len() >= MAX_TICKETS {
            // Drop the oldest ticket rather than growing without bound.
            if let Some(oldest) = self
                .tickets
                .values()
                .min_by_key(|t| t.created_at_ms)
                .map(|t| t.ticket_id.clone())
            {
                self.tickets.remove(&oldest);
            }
        }
        self.seq += 1;
        let id_hash = mix(
            self.salt,
            &[self.seq.to_le_bytes(), now_ms.to_le_bytes()].concat(),
        );
        let ticket = ApprovalTicket {
            ticket_id: format!("apr_{id_hash:016x}"),
            fingerprint: verdict.fingerprint.clone(),
            level: verdict.level,
            categories: verdict.categories.clone(),
            summary: describe(verdict),
            created_at_ms: now_ms,
            expires_at_ms: now_ms + self.ttl_ms,
            status: ApprovalStatus::Pending,
            decided_at_ms: None,
            binding: self.binding(ctx),
        };
        self.tickets
            .insert(ticket.ticket_id.clone(), ticket.clone());
        Ok(Some(ticket))
    }

    pub fn get(&self, ticket_id: &str) -> Option<&ApprovalTicket> {
        self.tickets.get(ticket_id)
    }

    pub fn pending(&self) -> Vec<&ApprovalTicket> {
        self.tickets
            .values()
            .filter(|t| t.status == ApprovalStatus::Pending)
            .collect()
    }

    /// Marks expired tickets and forgets finished ones older than two TTLs.
    pub fn prune(&mut self, now_ms: i64) {
        let ttl = self.ttl_ms;
        for t in self.tickets.values_mut() {
            if matches!(t.status, ApprovalStatus::Pending | ApprovalStatus::Approved)
                && now_ms >= t.expires_at_ms
            {
                t.status = ApprovalStatus::Expired;
            }
        }
        self.tickets
            .retain(|_, t| t.status == ApprovalStatus::Pending || now_ms < t.expires_at_ms + ttl);
    }

    pub fn approve(&mut self, ticket_id: &str) -> Result<&ApprovalTicket, ApprovalError> {
        self.decide_at(ticket_id, true, now_ms())
    }

    pub fn deny(&mut self, ticket_id: &str) -> Result<&ApprovalTicket, ApprovalError> {
        self.decide_at(ticket_id, false, now_ms())
    }

    /// Records the human decision. Only pending, unexpired tickets can be decided.
    pub fn decide_at(
        &mut self,
        ticket_id: &str,
        approve: bool,
        now_ms: i64,
    ) -> Result<&ApprovalTicket, ApprovalError> {
        let t = self
            .tickets
            .get_mut(ticket_id)
            .ok_or_else(|| ApprovalError::NotFound(ticket_id.into()))?;
        if t.status == ApprovalStatus::Pending && now_ms >= t.expires_at_ms {
            t.status = ApprovalStatus::Expired;
        }
        match t.status {
            ApprovalStatus::Pending => {}
            ApprovalStatus::Expired => return Err(ApprovalError::Expired(ticket_id.into())),
            _ => return Err(ApprovalError::AlreadyDecided(ticket_id.into())),
        }
        t.status = if approve {
            ApprovalStatus::Approved
        } else {
            ApprovalStatus::Denied
        };
        t.decided_at_ms = Some(now_ms);
        Ok(t)
    }

    pub fn verify(
        &mut self,
        ticket_id: &str,
        ctx: &ActionContext,
    ) -> Result<FirewallDecision, ApprovalError> {
        self.verify_at(ticket_id, ctx, now_ms())
    }

    /// Checks that `ticket_id` approves exactly `ctx` and consumes it (single use).
    /// Returns [`FirewallDecision::HumanApproved`] for the delegation log.
    pub fn verify_at(
        &mut self,
        ticket_id: &str,
        ctx: &ActionContext,
        now_ms: i64,
    ) -> Result<FirewallDecision, ApprovalError> {
        let binding = self.binding(ctx);
        let t = self
            .tickets
            .get_mut(ticket_id)
            .ok_or_else(|| ApprovalError::NotFound(ticket_id.into()))?;
        if matches!(t.status, ApprovalStatus::Pending | ApprovalStatus::Approved)
            && now_ms >= t.expires_at_ms
        {
            t.status = ApprovalStatus::Expired;
        }
        let id = || ticket_id.to_string();
        match t.status {
            ApprovalStatus::Pending => Err(ApprovalError::Pending(id())),
            ApprovalStatus::Denied => Err(ApprovalError::Denied(id())),
            ApprovalStatus::Expired => Err(ApprovalError::Expired(id())),
            ApprovalStatus::Consumed => Err(ApprovalError::AlreadyUsed(id())),
            ApprovalStatus::Approved if t.binding != binding => Err(ApprovalError::Mismatch(id())),
            ApprovalStatus::Approved => {
                t.status = ApprovalStatus::Consumed;
                Ok(FirewallDecision::HumanApproved)
            }
        }
    }
}

fn describe(v: &FirewallVerdict) -> String {
    let mut parts = vec![v.summary()];
    if let Some(url) = &v.masked_url {
        parts.push(format!("url: {url}"));
    }
    if let Some(target) = &v.masked_target {
        parts.push(format!("target: {target:?}"));
    }
    if let Some(text) = &v.masked_text {
        parts.push(format!("text: {text:?}"));
    }
    parts.join(" | ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::firewall::classify;

    fn pay_ctx() -> ActionContext {
        ActionContext {
            url: Some("https://shop.example.com/cart".into()),
            action: Some("click".into()),
            target: Some("Place order".into()),
            ..Default::default()
        }
    }

    #[test]
    fn safe_needs_no_ticket_and_block_cannot_get_one() {
        let mut gate = ApprovalGate::default();
        let safe = ActionContext {
            url: Some("https://example.com".into()),
            action: Some("navigate".into()),
            ..Default::default()
        };
        assert_eq!(gate.request(&safe, &classify(&safe)), Ok(None));

        let blocked = ActionContext {
            url: Some("javascript:alert(1)".into()),
            action: Some("navigate".into()),
            ..Default::default()
        };
        assert!(matches!(
            gate.request(&blocked, &classify(&blocked)),
            Err(ApprovalError::Blocked(_))
        ));
        assert!(gate.pending().is_empty());
    }

    #[test]
    fn approve_then_verify_once() {
        let mut gate = ApprovalGate::new(60_000);
        let ctx = pay_ctx();
        let t = gate
            .request_at(&ctx, &classify(&ctx), 1_000)
            .unwrap()
            .unwrap();
        assert!(t.ticket_id.starts_with("apr_"));
        assert_eq!(t.status, ApprovalStatus::Pending);
        assert_eq!(t.expires_at_ms, 61_000);
        assert!(t.summary.contains("Place order"));
        assert_eq!(t.firewall_decision(), None);
        assert_eq!(gate.pending().len(), 1);

        assert_eq!(
            gate.verify_at(&t.ticket_id, &ctx, 2_000),
            Err(ApprovalError::Pending(t.ticket_id.clone()))
        );
        let decided = gate.decide_at(&t.ticket_id, true, 3_000).unwrap();
        assert_eq!(
            decided.firewall_decision(),
            Some(FirewallDecision::HumanApproved)
        );
        assert_eq!(
            gate.decide_at(&t.ticket_id, false, 3_500),
            Err(ApprovalError::AlreadyDecided(t.ticket_id.clone()))
        );
        assert_eq!(
            gate.verify_at(&t.ticket_id, &ctx, 4_000),
            Ok(FirewallDecision::HumanApproved)
        );
        assert_eq!(
            gate.verify_at(&t.ticket_id, &ctx, 4_100),
            Err(ApprovalError::AlreadyUsed(t.ticket_id.clone()))
        );
    }

    #[test]
    fn approval_is_bound_to_exact_action_and_text() {
        let mut gate = ApprovalGate::new(60_000);
        let ctx = ActionContext {
            url: Some("https://bank.kbstar.com/transfer".into()),
            action: Some("type".into()),
            target: Some("금액".into()),
            text: Some("10000".into()),
            ..Default::default()
        };
        let t = gate.request_at(&ctx, &classify(&ctx), 0).unwrap().unwrap();
        gate.decide_at(&t.ticket_id, true, 10).unwrap();
        let tampered = ActionContext {
            text: Some("10000000".into()),
            ..ctx.clone()
        };
        assert_eq!(
            gate.verify_at(&t.ticket_id, &tampered, 20),
            Err(ApprovalError::Mismatch(t.ticket_id.clone()))
        );
        // The mismatch does not burn the ticket; the right action still passes.
        assert!(gate.verify_at(&t.ticket_id, &ctx, 30).is_ok());
        // The salted binding never appears in serialized tickets.
        let json = serde_json::to_string(gate.get(&t.ticket_id).unwrap()).unwrap();
        assert!(!json.contains("binding"), "{json}");
    }

    #[test]
    fn denial_expiry_and_unknown_tickets() {
        let mut gate = ApprovalGate::new(1_000);
        let ctx = pay_ctx();
        let denied = gate.request_at(&ctx, &classify(&ctx), 0).unwrap().unwrap();
        let d = gate.decide_at(&denied.ticket_id, false, 10).unwrap();
        assert_eq!(d.firewall_decision(), Some(FirewallDecision::HumanDenied));
        assert_eq!(
            gate.verify_at(&denied.ticket_id, &ctx, 20),
            Err(ApprovalError::Denied(denied.ticket_id.clone()))
        );

        let late = gate.request_at(&ctx, &classify(&ctx), 0).unwrap().unwrap();
        assert_ne!(late.ticket_id, denied.ticket_id);
        assert_eq!(
            gate.decide_at(&late.ticket_id, true, 5_000),
            Err(ApprovalError::Expired(late.ticket_id.clone()))
        );

        let approved_late = gate
            .request_at(&ctx, &classify(&ctx), 10_000)
            .unwrap()
            .unwrap();
        gate.decide_at(&approved_late.ticket_id, true, 10_100)
            .unwrap();
        assert_eq!(
            gate.verify_at(&approved_late.ticket_id, &ctx, 11_000),
            Err(ApprovalError::Expired(approved_late.ticket_id.clone()))
        );

        assert!(matches!(
            gate.verify_at("apr_nope", &ctx, 0),
            Err(ApprovalError::NotFound(_))
        ));
        assert!(gate.approve("apr_nope").is_err());

        // Finished tickets are forgotten after two TTLs.
        gate.prune(100_000);
        assert!(gate.get(&denied.ticket_id).is_none());
    }

    #[test]
    fn requested_ticket_verifies_only_after_approval() {
        let mut gate = ApprovalGate::new(60_000);
        let ctx = pay_ctx();
        let t = gate
            .request_at(&ctx, &classify(&ctx), 1_000)
            .unwrap()
            .unwrap();
        let id = t.ticket_id.clone();

        // Before any human decision the ticket must not authorize the action.
        assert_eq!(
            gate.verify_at(&id, &ctx, 1_500),
            Err(ApprovalError::Pending(id.clone()))
        );
        // A failed verify on a pending ticket leaves it pending.
        assert_eq!(gate.get(&id).unwrap().status, ApprovalStatus::Pending);
        assert_eq!(gate.pending().len(), 1);

        let decided = gate.decide_at(&id, true, 2_000).unwrap();
        assert_eq!(decided.status, ApprovalStatus::Approved);
        assert_eq!(decided.decided_at_ms, Some(2_000));
        assert!(gate.pending().is_empty());

        assert_eq!(
            gate.verify_at(&id, &ctx, 2_500),
            Ok(FirewallDecision::HumanApproved)
        );
        assert_eq!(gate.get(&id).unwrap().status, ApprovalStatus::Consumed);
        assert_eq!(
            gate.get(&id).unwrap().firewall_decision(),
            Some(FirewallDecision::HumanApproved)
        );
    }

    #[test]
    fn denied_ticket_never_verifies_and_cannot_be_reapproved() {
        let mut gate = ApprovalGate::new(60_000);
        let ctx = pay_ctx();
        let t = gate.request_at(&ctx, &classify(&ctx), 0).unwrap().unwrap();
        let id = t.ticket_id.clone();

        gate.decide_at(&id, false, 100).unwrap();
        assert_eq!(
            gate.verify_at(&id, &ctx, 200),
            Err(ApprovalError::Denied(id.clone()))
        );

        // A later approval attempt is rejected and does not flip the decision.
        assert_eq!(
            gate.decide_at(&id, true, 300),
            Err(ApprovalError::AlreadyDecided(id.clone()))
        );
        assert_eq!(
            gate.decide_at(&id, false, 310),
            Err(ApprovalError::AlreadyDecided(id.clone()))
        );
        let stored = gate.get(&id).unwrap();
        assert_eq!(stored.status, ApprovalStatus::Denied);
        assert_eq!(stored.decided_at_ms, Some(100));
        assert_eq!(
            stored.firewall_decision(),
            Some(FirewallDecision::HumanDenied)
        );
        assert_eq!(
            gate.verify_at(&id, &ctx, 400),
            Err(ApprovalError::Denied(id.clone()))
        );
    }

    #[test]
    fn expired_tickets_fail_verify_and_prune_keeps_valid_ones() {
        // Time is injected through the *_at methods; nothing sleeps.
        let mut gate = ApprovalGate::new(1_000);
        let ctx = pay_ctx();
        let v = classify(&ctx);

        // Approved, but used only after its TTL.
        let old = gate.request_at(&ctx, &v, 0).unwrap().unwrap();
        gate.decide_at(&old.ticket_id, true, 500).unwrap();
        // Never decided.
        let stale = gate.request_at(&ctx, &v, 0).unwrap().unwrap();
        // Still valid at the prune time below.
        let fresh = gate.request_at(&ctx, &v, 5_000).unwrap().unwrap();
        // `request_at` itself prunes at 5_000, which is past 2 TTLs for the old ones.
        assert!(gate.get(&old.ticket_id).is_none());
        assert!(gate.get(&stale.ticket_id).is_none());
        assert_eq!(
            gate.get(&fresh.ticket_id).unwrap().status,
            ApprovalStatus::Pending
        );

        let mut gate = ApprovalGate::new(1_000);
        let old = gate.request_at(&ctx, &v, 0).unwrap().unwrap();
        gate.decide_at(&old.ticket_id, true, 500).unwrap();
        let stale = gate.request_at(&ctx, &v, 0).unwrap().unwrap();
        let approved_fresh = gate.request_at(&ctx, &v, 900).unwrap().unwrap();
        gate.decide_at(&approved_fresh.ticket_id, true, 950)
            .unwrap();

        // Expiry is inclusive: at exactly `expires_at_ms` the ticket is no longer valid.
        assert_eq!(old.expires_at_ms, 1_000);
        assert_eq!(
            gate.verify_at(&old.ticket_id, &ctx, 1_000),
            Err(ApprovalError::Expired(old.ticket_id.clone()))
        );

        // Within two TTLs prune marks expired tickets but keeps them for inspection.
        gate.prune(1_500);
        assert_eq!(
            gate.get(&stale.ticket_id).unwrap().status,
            ApprovalStatus::Expired
        );
        assert_eq!(
            gate.get(&old.ticket_id).unwrap().status,
            ApprovalStatus::Expired
        );
        assert_eq!(
            gate.get(&approved_fresh.ticket_id).unwrap().status,
            ApprovalStatus::Approved
        );
        assert!(gate.pending().is_empty());
        assert_eq!(
            gate.verify_at(&stale.ticket_id, &ctx, 1_500),
            Err(ApprovalError::Expired(stale.ticket_id.clone()))
        );
        assert_eq!(
            gate.decide_at(&stale.ticket_id, true, 1_500),
            Err(ApprovalError::Expired(stale.ticket_id.clone()))
        );
        // The unexpired approved ticket survived prune and still works.
        assert_eq!(
            gate.verify_at(&approved_fresh.ticket_id, &ctx, 1_600),
            Ok(FirewallDecision::HumanApproved)
        );

        // Past two TTLs the expired tickets are forgotten; a still-valid one stays.
        let live = gate.request_at(&ctx, &v, 2_500).unwrap().unwrap();
        gate.prune(3_000);
        assert!(gate.get(&old.ticket_id).is_none());
        assert!(gate.get(&stale.ticket_id).is_none());
        assert_eq!(
            gate.get(&live.ticket_id).unwrap().status,
            ApprovalStatus::Pending
        );
        assert_eq!(gate.pending().len(), 1);
        assert_eq!(
            gate.verify_at(&stale.ticket_id, &ctx, 3_000),
            Err(ApprovalError::NotFound(stale.ticket_id.clone()))
        );
        gate.decide_at(&live.ticket_id, true, 3_100).unwrap();
        assert_eq!(
            gate.verify_at(&live.ticket_id, &ctx, 3_200),
            Ok(FirewallDecision::HumanApproved)
        );
    }

    #[test]
    fn unknown_ticket_is_not_found_everywhere() {
        let mut gate = ApprovalGate::new(60_000);
        let ctx = pay_ctx();
        let real = gate.request_at(&ctx, &classify(&ctx), 0).unwrap().unwrap();
        let missing = "apr_does_not_exist";

        assert_eq!(
            gate.verify_at(missing, &ctx, 10),
            Err(ApprovalError::NotFound(missing.into()))
        );
        assert_eq!(
            gate.decide_at(missing, true, 10),
            Err(ApprovalError::NotFound(missing.into()))
        );
        assert_eq!(
            gate.decide_at(missing, false, 10),
            Err(ApprovalError::NotFound(missing.into()))
        );
        assert_eq!(
            gate.approve(missing),
            Err(ApprovalError::NotFound(missing.into()))
        );
        assert_eq!(
            gate.deny(missing),
            Err(ApprovalError::NotFound(missing.into()))
        );
        assert_eq!(
            gate.verify(missing, &ctx),
            Err(ApprovalError::NotFound(missing.into()))
        );
        assert!(gate.get(missing).is_none());

        // Lookups for unknown ids do not disturb existing tickets.
        assert_eq!(gate.pending().len(), 1);
        assert_eq!(
            gate.get(&real.ticket_id).unwrap().status,
            ApprovalStatus::Pending
        );
    }

    #[test]
    fn ticket_store_is_bounded() {
        let mut gate = ApprovalGate::new(i64::MAX / 4);
        let ctx = pay_ctx();
        let v = classify(&ctx);
        let first = gate.request_at(&ctx, &v, 0).unwrap().unwrap();
        for i in 1..=MAX_TICKETS as i64 {
            gate.request_at(&ctx, &v, i).unwrap();
        }
        assert_eq!(gate.pending().len(), MAX_TICKETS);
        assert!(gate.get(&first.ticket_id).is_none());
    }
}
