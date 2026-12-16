//! Febeco Action Firewall.
//!
//! Classifies what a background agent is about to do — from the target URL, the action kind,
//! the element label and the text being entered — into [`RiskLevel::Safe`],
//! [`RiskLevel::RequireApproval`] or [`RiskLevel::Block`]:
//!
//! | Category | Default level |
//! | :--- | :--- |
//! | Payment / purchase, money transfer | approval |
//! | Password, OTP, PIN or API-key entry | approval |
//! | External send: mail, post, publish, deploy, upload, share | approval |
//! | File / data deletion | approval |
//! | Account deletion / termination (탈퇴, close account) | **block** |
//! | Any mutating action on a sensitive domain (banks, payments, 정부24 / `*.go.kr`) | approval |
//! | Card / national-id / token typed into a page | approval |
//! | Credentials or secrets sent over plain `http://` | **block** |
//! | `javascript:` / `data:` / `vbscript:` URLs, user-blocked domains | **block** |
//!
//! Every verdict carries masked copies of the URL, label and text (passwords are never echoed),
//! and [`ApprovalGate`] turns approval verdicts into single-use, expiring, action-bound tickets.

mod approval;
mod firewall;
mod mask;

pub use approval::{ApprovalError, ApprovalGate, ApprovalStatus, ApprovalTicket};
pub use firewall::{
    classify, ActionContext, ActionFirewall, FirewallPolicy, FirewallVerdict, RiskCategory,
    RiskFinding, RiskLevel,
};
pub use mask::{mask_input, mask_password, PASSWORD_MASK};

pub use febeco_contracts::context_vault::FirewallDecision;
