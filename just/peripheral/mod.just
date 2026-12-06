set working-directory := "../.."

import "nrf.just"
import "rf.just"

# Verify provider profiles have aligned GATT semantics and isolated RF identities.
profiles-check:
    python -m tools.rf.check_profiles
