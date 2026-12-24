package com.limelight;

import org.junit.Test;
import static org.junit.Assert.*;

public class RouteProfileSyncTest {
    @Test public void latePathChangeRetriesUntilAppliedWithoutTouchingAnUnchangedRoute() {
        RouteProfileSync sync = new RouteProfileSync();
        sync.applied(2);
        assertFalse(sync.begin(2, 5000));
        assertTrue(sync.begin(1, 18000));
        assertFalse(sync.begin(1, 18100));
        assertTrue(sync.begin(1, 19000));
        sync.applied(1);
        assertFalse(sync.begin(1, 24000));
        assertTrue(sync.begin(0, 25000));
        assertFalse(sync.begin(1, 25010));
        assertTrue(sync.begin(0, 25020));
    }

    @Test public void rejectedProfileStopsRetryingUntilRouteOrDecoderChanges() {
        RouteProfileSync sync = new RouteProfileSync();
        sync.applied(0);
        assertTrue(sync.begin(2, 0));
        assertTrue(sync.begin(2, 1000));
        assertTrue(sync.begin(2, 3000));
        assertFalse(sync.begin(2, 60000));
        sync.onDecoderReady();
        assertTrue(sync.begin(2, 60001));
    }
}
