package com.limelight.utils;

import android.content.ComponentName;
import android.content.Context;
import android.content.Intent;
import android.content.ServiceConnection;
import android.os.IBinder;

import androidx.annotation.NonNull;
import androidx.annotation.Nullable;

import com.limelight.LimeLog;
import com.limelight.diagnostics.LogSubsystem;

import java.util.ArrayDeque;
import java.util.ArrayList;
import java.util.List;

public final class SafeServiceBinder<T extends IBinder> {
    private static final int MAX_PENDING_ACTIONS = 32;

    public interface Listener<T extends IBinder> {
        void onConnected(@NonNull T binder);
        void onDisconnected();
    }

    public interface BinderAction<T extends IBinder> {
        void run(@NonNull T binder);
    }

    private final Class<T> binderClass;
    private final String tag;
    private final Listener<T> listener;
    private final Object lock = new Object();
    private final ArrayDeque<BinderAction<T>> pendingActions = new ArrayDeque<>();
    private boolean bindRequested = false;
    private long bindGeneration = 0L;
    private volatile T activeBinder = null;
    private ServiceConnection activeConnection = null;

    public SafeServiceBinder(
            @NonNull Class<T> binderClass,
            @NonNull String tag,
            @Nullable Listener<T> listener
    ) {
        this.binderClass = binderClass;
        this.tag = tag;
        this.listener = listener;
    }

    private ServiceConnection createConnectionForGeneration(final long generation) {
        return new ServiceConnection() {
            @Override
            public void onServiceConnected(ComponentName name, IBinder service) {
                if (!binderClass.isInstance(service)) {
                    LimeLog.error(LogSubsystem.APP, "SVC_BINDER_TYPE_MISMATCH",
                            "Unexpected binder class for " + tag + ": "
                                    + (service != null ? service.getClass().getName() : "null"),
                            null);
                    return;
                }
                T typed = binderClass.cast(service);
                List<BinderAction<T>> actionsToRun;
                synchronized (lock) {
                    if (bindGeneration != generation || !bindRequested) {
                        return;
                    }
                    activeBinder = typed;
                    actionsToRun = new ArrayList<>(pendingActions);
                    pendingActions.clear();
                }
                if (listener != null) {
                    listener.onConnected(typed);
                }
                for (BinderAction<T> action : actionsToRun) {
                    try {
                        action.run(typed);
                    } catch (Throwable t) {
                        LimeLog.error(LogSubsystem.APP, "SVC_DEFERRED_ACTION_ERR",
                                "Deferred service action failed on " + tag, t);
                    }
                }
            }

            @Override
            public void onServiceDisconnected(ComponentName name) {
                synchronized (lock) {
                    if (bindGeneration != generation) {
                        return;
                    }
                    activeBinder = null;
                }
                if (listener != null) {
                    listener.onDisconnected();
                }
            }
        };
    }

    public boolean bind(@NonNull Context context, @NonNull Intent intent, int flags) {
        final long gen;
        final ServiceConnection conn;
        synchronized (lock) {
            if (bindRequested) {
                return true;
            }
            bindRequested = true;
            gen = ++bindGeneration;
            conn = createConnectionForGeneration(gen);
            activeConnection = conn;
        }
        try {
            boolean ok = context.bindService(intent, conn, flags);
            if (!ok) {
                synchronized (lock) {
                    if (bindGeneration == gen && activeConnection == conn) {
                        activeConnection = null;
                        activeBinder = null;
                        bindRequested = false;
                    }
                }
                LimeLog.warn(LogSubsystem.APP, "SVC_BIND_REJECTED",
                        "bindService returned false for " + tag);
            }
            return ok;
        } catch (Throwable t) {
            synchronized (lock) {
                if (bindGeneration == gen && activeConnection == conn) {
                    activeConnection = null;
                    activeBinder = null;
                    bindRequested = false;
                }
            }
            LimeLog.error(LogSubsystem.APP, "SVC_BIND_EXCEPTION",
                    "bindService threw exception for " + tag, t);
            return false;
        }
    }

    public void unbind(@NonNull Context context) {
        final ServiceConnection connToUnbind;
        synchronized (lock) {
            if (!bindRequested) {
                return;
            }
            bindRequested = false;
            ++bindGeneration;
            connToUnbind = activeConnection;
            activeConnection = null;
            activeBinder = null;
            pendingActions.clear();
        }
        if (connToUnbind == null) {
            return;
        }
        try {
            context.unbindService(connToUnbind);
        } catch (IllegalArgumentException e) {
            LimeLog.warn(LogSubsystem.APP, "SVC_UNBIND_NOT_REGISTERED",
                    "ServiceConnection already unregistered for " + tag, e);
        } catch (Throwable t) {
            LimeLog.error(LogSubsystem.APP, "SVC_UNBIND_EXCEPTION",
                    "Unexpected error unbinding " + tag, t);
        }
    }

    @Nullable
    public T getBinder() {
        return activeBinder;
    }

    public boolean isConnected() {
        synchronized (lock) {
            return activeBinder != null && bindRequested;
        }
    }

    public boolean isBindRequested() {
        synchronized (lock) {
            return bindRequested;
        }
    }

    public void runWhenConnected(@NonNull BinderAction<T> action) {
        T current;
        synchronized (lock) {
            current = activeBinder;
            if (current == null) {
                if (pendingActions.size() >= MAX_PENDING_ACTIONS) {
                    pendingActions.pollFirst();
                }
                pendingActions.addLast(action);
                return;
            }
        }
        try {
            action.run(current);
        } catch (Throwable t) {
            LimeLog.error(LogSubsystem.APP, "SVC_IMMEDIATE_ACTION_ERR",
                    "Immediate service action failed on " + tag, t);
        }
    }
}
