// Keep all outputs under app/build, next to the JNI library from scripts/build-jni.sh.
rootProject.layout.buildDirectory = file("../build")

subprojects {
    layout.buildDirectory = rootProject.layout.buildDirectory.dir(name)
}
