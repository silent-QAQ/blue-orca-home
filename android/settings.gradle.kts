// 国内镜像优先（阿里云 / 腾讯云 / 华为云均镜像 Google Maven 的 AndroidX 与 AGP 构件），
// 并保留官方源作为缺失构件兜底。镜像只开放 Google 组，避免影响 Maven Central 构件。
pluginManagement {
    repositories {
        maven("https://maven.aliyun.com/repository/google") {
            content { includeGroupByRegex("androidx.*"); includeGroupByRegex("com\\.android.*"); includeGroupByRegex("com\\.google.*") }
        }
        maven("https://mirrors.tencent.com/nexus/repository/maven-public/") {
            content { includeGroupByRegex("androidx.*"); includeGroupByRegex("com\\.android.*"); includeGroupByRegex("com\\.google.*") }
        }
        maven("https://repo.huaweicloud.com/repository/maven/") {
            content { includeGroupByRegex("androidx.*"); includeGroupByRegex("com\\.android.*"); includeGroupByRegex("com\\.google.*") }
        }
        google { content { includeGroupByRegex("androidx.*"); includeGroupByRegex("com\\.android.*"); includeGroupByRegex("com\\.google.*") } }
        maven("https://maven.aliyun.com/repository/public")
        mavenCentral()
        gradlePluginPortal()
    }
}

dependencyResolutionManagement {
    repositoriesMode.set(RepositoriesMode.FAIL_ON_PROJECT_REPOS)
    repositories {
        maven("https://maven.aliyun.com/repository/google") {
            content { includeGroupByRegex("androidx.*"); includeGroupByRegex("com\\.android.*"); includeGroupByRegex("com\\.google.*") }
        }
        maven("https://mirrors.tencent.com/nexus/repository/maven-public/") {
            content { includeGroupByRegex("androidx.*"); includeGroupByRegex("com\\.android.*"); includeGroupByRegex("com\\.google.*") }
        }
        maven("https://repo.huaweicloud.com/repository/maven/") {
            content { includeGroupByRegex("androidx.*"); includeGroupByRegex("com\\.android.*"); includeGroupByRegex("com\\.google.*") }
        }
        google { content { includeGroupByRegex("androidx.*"); includeGroupByRegex("com\\.android.*"); includeGroupByRegex("com\\.google.*") } }
        maven("https://maven.aliyun.com/repository/public")
        mavenCentral()
    }
}

rootProject.name = "BlueOrcaHome"
include(":app")
include(":terminal-emulator", ":terminal-view")
val localTermuxSource = file("../../termux-app-master")
val repositoryTermuxSource = file("../termux-app")
val termuxSource = providers.gradleProperty("termuxSource").orNull?.let(::file)
    ?: if (localTermuxSource.isDirectory) localTermuxSource else repositoryTermuxSource
project(":terminal-emulator").projectDir = termuxSource.resolve("terminal-emulator")
project(":terminal-view").projectDir = termuxSource.resolve("terminal-view")
