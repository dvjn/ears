# JNA and the generated bindings find each other by name, from native code too.
-keep class com.sun.jna.** { *; }
-keep class uniffi.** { *; }
-dontwarn java.awt.**
