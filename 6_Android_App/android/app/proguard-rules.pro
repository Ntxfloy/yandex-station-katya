# JNI: имена native-методов должны совпадать с экспортами libkatya_core.so
-keep class com.katya.cast.core.KatyaCore { *; }
-keepclasseswithmembernames,includedescriptorclasses class * {
    native <methods>;
}
