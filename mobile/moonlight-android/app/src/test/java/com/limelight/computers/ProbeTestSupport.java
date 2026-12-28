package com.limelight.computers;

import android.content.Context;

import java.util.ArrayList;
import java.util.function.BooleanSupplier;

/** Give Game lifecycle tests a subscribed device page without starting any network workers. */
public final class ProbeTestSupport {
    private ProbeTestSupport() {}

    public static BooleanSupplier subscribedDevicePage(Context context) {
        var devices = new ArrayList<PollingTuple>();
        var hub = new ComputerStateHub(context, devices, new ComputerMeshRoutes(devices), () -> {});
        hub.addSubscriber(ignored -> {});
        return hub::shouldRunBackgroundProbes;
    }
}
