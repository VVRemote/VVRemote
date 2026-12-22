# Don't obfuscate code
-dontobfuscate

# Preserve generic signatures, inner classes, and Gson @SerializedName annotations under R8 shrinking
-keepattributes Signature,InnerClasses,EnclosingMethod,*Annotation*
-keepclassmembers class * {
    @com.google.gson.annotations.SerializedName <fields>;
}

# Our code
-keep class com.limelight.binding.input.evdev.* {*;}

# EasyTier JNI bridge, Route A+ Gson payloads, Fragment recreation & XML-inflated custom views/preferences
-keep,includedescriptorclasses class com.easytier.jni.** { *; }
-keep class com.easytier.jni.EasyTierJNI { *; }
-keep class com.limelight.easytier.EasyTierTomlBuilder$PeerPipeConfigPayload {
    <init>(...);
    <fields>;
}
-keep public class com.limelight.easytier.EasyTierSettingsActivity$EasyTierPreferenceFragment {
    public <init>();
}
-keep public class com.limelight.preferences.StreamSettingsFragment {
    public <init>();
}
-keep public class com.limelight.ui.sidebar.PillSwitchView {
    public <init>(android.content.Context);
    public <init>(android.content.Context, android.util.AttributeSet);
}
-keep public class com.limelight.ui.sidebar.SidebarOverlayRootView {
    public <init>(android.content.Context);
    public <init>(android.content.Context, android.util.AttributeSet);
}

# KeyMapper - keep all VK_* fields for reflection
-keep class com.limelight.utils.KeyMapper {*;}

# KeyConfigHelper - keep classes, constructors, and fields for Gson
-keep class com.limelight.utils.KeyConfigHelper { *; }
-keep class com.limelight.utils.KeyConfigHelper$ShortcutFile {
    <init>(...);
    <fields>;
}
-keep class com.limelight.utils.KeyConfigHelper$Shortcut {
    <init>(...);
    <fields>;
}

# Keep TensorFlow Lite GPU delegate classes that R8 might incorrectly remove
-keep class org.tensorflow.lite.gpu.** { *; }
-keep class org.opencv.** { *; }

# Read-only import of previously selected defaults (Gson DTOs)
-keep class com.limelight.profiles.ProfilesManager$ProfilesData {
    <init>(...);
    <fields>;
    *;
}
-keep class com.limelight.profiles.SettingsProfile {
    <init>(...);
    <fields>;
    *;
}

# Moonlight common JNI callbacks & native bridge
-keep,includedescriptorclasses class com.limelight.nvstream.jni.* {*;}
-keep class com.limelight.nvstream.jni.MoonBridge { *; }

# Okio
-keep class sun.misc.Unsafe {*;}
-dontwarn java.nio.file.*
-dontwarn org.codehaus.mojo.animal_sniffer.IgnoreJRERequirement
-dontwarn okio.**

# BouncyCastle
-keep class org.bouncycastle.jcajce.provider.asymmetric.* {*;}
-keep class org.bouncycastle.jcajce.provider.asymmetric.util.* {*;}
-keep class org.bouncycastle.jcajce.provider.asymmetric.rsa.* {*;}
-keep class org.bouncycastle.jcajce.provider.digest.** {*;}
-keep class org.bouncycastle.jcajce.provider.symmetric.** {*;}
-keep class org.bouncycastle.jcajce.spec.* {*;}
-keep class org.bouncycastle.jce.** {*;}
-dontwarn javax.naming.**

# jMDNS
-dontwarn javax.jmdns.impl.DNSCache
-dontwarn org.slf4j.**

# MPAndroidChart
-keep class com.github.mikephil.charting.** { *; }
-dontwarn com.github.mikephil.charting.**

# VSP/1 Next-Gen QUIC Native Bridge & Gson DTOs
-keep,includedescriptorclasses class com.limelight.vibe.VibeQuicNativeBridge { *; }
-keep class com.limelight.vibe.VibeObservabilityController$E2eDiagnosticReport { <init>(...); <fields>; }
-keep class com.limelight.vibe.VibeEd25519IdentityManager$PinnedHostRecord { <init>(...); <fields>; }
-keep class com.limelight.vibe.VibeHostDiscoveryBridge$LanHostAnnouncement { <init>(...); <fields>; }
-dontwarn com.google.zxing.**
-keep class com.limelight.vibe.VibeMediaCapCatalog {
    <init>(...);
    <fields>;
    *;
}
-keep class com.limelight.vibe.VibeMediaCapCatalog$* {
    <init>(...);
    <fields>;
    *;
}
