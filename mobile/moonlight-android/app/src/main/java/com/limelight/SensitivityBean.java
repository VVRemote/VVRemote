package com.limelight;

public class SensitivityBean {
    private float lastAbsoluteX = -1f;
    private float lastAbsoluteY = -1f;
    private float lastRelativelyX = -1f;
    private float lastRelativelyY = -1f;

    public void reset() {
        lastAbsoluteX = -1f;
        lastAbsoluteY = -1f;
        lastRelativelyX = -1f;
        lastRelativelyY = -1f;
    }

    public float getLastAbsoluteX() {
        return lastAbsoluteX;
    }

    public void setLastAbsoluteX(float lastAbsoluteX) {
        this.lastAbsoluteX = lastAbsoluteX;
    }

    public float getLastAbsoluteY() {
        return lastAbsoluteY;
    }

    public void setLastAbsoluteY(float lastAbsoluteY) {
        this.lastAbsoluteY = lastAbsoluteY;
    }

    public float getLastRelativelyX() {
        return lastRelativelyX;
    }

    public void setLastRelativelyX(float lastRelativelyX) {
        this.lastRelativelyX = lastRelativelyX;
    }

    public float getLastRelativelyY() {
        return lastRelativelyY;
    }

    public void setLastRelativelyY(float lastRelativelyY) {
        this.lastRelativelyY = lastRelativelyY;
    }
}
