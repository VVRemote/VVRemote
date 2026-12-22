package com.limelight.profiles;

import com.google.gson.annotations.SerializedName;

import java.util.Map;
import java.util.UUID;

/** Read-only DTO for importing an existing active preset. */
public final class SettingsProfile {
    @SerializedName("uuid")
    private UUID uuid;

    @SerializedName("name")
    private String name;

    @SerializedName("createdUtc")
    private long createdUtc;

    @SerializedName("modifiedUtc")
    private long modifiedUtc;

    @SerializedName("options")
    private Map<String, Object> options;

    public SettingsProfile() {
    }

    public SettingsProfile(UUID uuid, String name, long createdUtc, long modifiedUtc, Map<String, Object> options) {
        this.uuid = uuid;
        this.name = name;
        this.createdUtc = createdUtc;
        this.modifiedUtc = modifiedUtc;
        this.options = options;
    }

    public UUID getUuid() {
        return uuid;
    }

    public String getName() {
        return name;
    }

    public long getCreatedUtc() {
        return createdUtc;
    }

    public long getModifiedUtc() {
        return modifiedUtc;
    }

    public Map<String, Object> getOptions() {
        return options;
    }

}
