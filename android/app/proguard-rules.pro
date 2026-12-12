# JNA + UniFFI generated bindings are reached reflectively from native code.
-keep class com.sun.jna.** { *; }
-keep class * implements com.sun.jna.** { *; }
-keep class uniffi.terralink_core.** { *; }
-dontwarn java.awt.**
-dontwarn com.sun.jna.**
# JNI entry points of the AAudio bridge
-keep class my.rfhn.app.terralink.audio.NativeAudio { native <methods>; }
