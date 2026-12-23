# Data flow

These diagrams show how data moves through the implemented adapter. Read each
sequence from top to bottom: solid arrows are requests or calls, dashed arrows
are responses, and open arrowheads mark asynchronous messages or work.
Unlike the [architecture graph](architecture.md), return paths are explicit.

## Read funds

The session supplies the verified address. The client fetches the Head's UTxO response
and filters its outputs locally before returning typed data to the application.
The session uses the same menu definition to resolve input and build the reply.

```mermaid
sequenceDiagram
    participant User as Agent or A2A client
    participant API as A2A transport
    participant App as Application
    participant Identity as Identity sessions and menu rules
    participant Client as HydraClient transport
    participant Ledger as Cardano ledger implementation
    participant Node as Hydra node

    User->>API: Menu input 5, contextId, sessionToken
    API->>App: Decoded menu request
    App->>Identity: Resolve session and menu decision
    Identity-->>App: ViewFunds decision and MenuReply
    App->>Identity: Recheck session and obtain verified participant
    Identity-->>App: Participant with verified address
    App->>Client: Read Head
    Client->>Node: GET /head
    Node-->>Client: Head state and identifier JSON
    Client-->>App: Typed HeadInformation
    Note over App: Require an Open Head
    App->>Client: Read UTxOs with verified-address filter
    opt Expected Head configured
        Client->>Node: GET /head
        Node-->>Client: Head identifier for preflight check
    end
    Client->>Node: GET /snapshot/utxo
    Node-->>Client: UTxO response JSON
    Client->>Ledger: Decode complete UTxO response, then filter by address
    Ledger-->>Client: Typed UtxoInformation
    Client-->>App: Typed UtxoInformation
    App-->>API: MenuReply containing MenuContent::Funds
    API-->>User: A2A JSON with menu and address/l1/l2 funds
```

This shows the successful path. An unavailable action starts no funds query;
an upstream failure is rendered as an error, never an empty balance. Head and
UTxO queries are separate observations, not an atomic balance reservation.
L1 funds currently report `notConfigured`.

## Verify ownership of an address

The agent receives a browser link. The browser returns a signed proof, and the
session stores the verified address for later menu requests.

```mermaid
sequenceDiagram
    participant Agent as Agent or A2A client
    participant API as A2A transport and application
    participant Identity as Identity sessions
    participant Proof as Cardano ownership verification
    participant Browser as Browser verification page
    participant Web as Identity HTTP routes

    Agent->>API: Menu input 3 with conversation credentials
    API->>Identity: Resolve ConnectAddress and issue verification link
    Identity-->>API: Session view and browser link
    API-->>Agent: Menu JSON with verification link
    Note over Agent,Browser: User opens the link
    Browser->>Web: Request challenge for selected address
    Web->>Identity: Prepare challenge bound to session and address
    Identity-->>Web: Typed challenge
    Web-->>Browser: Challenge JSON
    Browser->>Browser: Sign locally using wallet or key file
    Browser->>Web: POST signed ownership proof
    Web->>Identity: Verify proof and consume challenge atomically
    Identity->>Proof: Verify signature against address and challenge payload
    Proof-->>Identity: Valid proof or typed error
    Identity->>Identity: Recheck expiry and store verified address
    Identity-->>Web: Verification succeeded
    Web-->>Browser: Verified status JSON
    Agent->>API: Menu input 4 with conversation credentials
    API->>Identity: Read session state
    Identity-->>API: Verified participant
    API-->>Agent: Updated menu and identity JSON
```

The browser does not push a result into the agent's chat. The agent reads the
updated session through another A2A request. Ownership verification does not
authorize spending, and private keys stay in the wallet or browser.

## Sign and submit a prepared L2 transaction

This flow applies when a Rust application supplies a signing session. The browser
receives an acknowledgement while a tracked job handles submission and confirmation.

```mermaid
sequenceDiagram
    participant Browser as Browser signing page
    participant Signing as Signing HTTP routes and service
    participant Model as Signing model and shared state
    participant Ledger as Cardano transaction implementation
    participant Client as HydraClient and confirmation observer
    participant Node as Hydra node
    participant Agent as Agent through A2A

    Browser->>Signing: GET signing request using signer token
    Signing->>Model: Validate token and read prepared transaction
    Model-->>Signing: Transaction and signer details
    Signing-->>Browser: Signing request JSON
    Browser->>Browser: Review and sign locally
    Browser->>Signing: POST transaction CBOR with witnesses
    Signing->>Model: Validate payload and merge signatures atomically
    Model->>Ledger: Decode, verify witnesses and compare payload
    Ledger-->>Model: Verified transaction operations
    Model->>Model: Check signer eligibility and preserve existing signatures
    Model->>Ledger: Merge candidate signatures and encode exact payload
    Ledger-->>Model: Encoded transaction or error
    Model->>Model: Commit candidate only after successful encoding
    Model-->>Signing: Waiting for signers or ready to submit
    opt All required signatures present
        Signing->>Signing: Register tracked submission job
    end
    Signing-->>Browser: HTTP 202, accepted true
    Note over Signing,Client: Ready job runs independently of browser response timing
    opt Submission job registered
        Signing-)Client: Submit signed transaction and await outcome
        Client->>Ledger: Decode submission bytes and obtain transaction ID
        Ledger-->>Client: Transaction ID from validated CBOR
        Client->>Node: GET /head for submission preflight
        Node-->>Client: Open Head and matching identifier
        Client->>Node: Connect WebSocket observer
        Node-)Client: Ready Greetings for expected Head
        par HTTP submission
            Client->>Ledger: Encode transaction envelope
            Ledger-->>Client: Cardano submission payload
            Client->>Node: POST /transaction exactly once
            Node-->>Client: Submission HTTP response
        and WebSocket observation
            Node-)Client: Matching TxValid, TxInvalid or SnapshotConfirmed events
        end
        Client->>Client: Reconcile typed evidence and observation deadline
        Client-->>Signing: SubmissionOutcome or pre-submission error
        Signing->>Model: Store typed final outcome
    end
    Agent->>Signing: Read signing-status through A2A and Application
    Signing->>Model: Read current phase and outcome
    Model-->>Signing: Typed state
    Signing-->>Agent: SigningStatus rendered as A2A JSON
```

HTTP and WebSocket evidence may arrive in either order; reconciliation can
finish once it has sufficient evidence. Acceptance is distinct from snapshot
confirmation. The result may remain pending or unknown, and the adapter does
not automatically retry transaction submission. The A2A status request can
also happen while signatures or submission are still pending.

Prepared L1 signing uses the same signature collection, then posts to Hydra's
`/cardano-transaction` endpoint. It reports submission to L1, not L1 confirmation;
it does not use the L2 confirmation observer shown above.

For shutdown behavior and source-file navigation, see the
[architecture guide](architecture.md). Choice 8 loads the asset inventory.
The session handles asset selection, quantity edits, ADA entry and review locally.
Publishing and settling an offer are still pending.
