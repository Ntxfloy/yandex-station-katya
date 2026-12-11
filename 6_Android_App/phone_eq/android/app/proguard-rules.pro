# JNI: native-методы должны совпадать с экспортами libkatya_eq.so
-keep class com.katya.eq.core.EqCore { *; }
-keepclasseswithmembernames,includedescriptorclasses class * {
    native <methods>;
}
