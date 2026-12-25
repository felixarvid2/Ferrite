# JNI entry points are looked up by name from libferrite_android.so.
-keep class se.ferrite.browser.adblock.Native { *; }
-keep class se.ferrite.browser.sync.Native { *; }
# The sync engine calls these by name.
-keep interface se.ferrite.browser.sync.HostCallbacks { *; }
-keepclassmembers class * implements se.ferrite.browser.sync.HostCallbacks { *; }
