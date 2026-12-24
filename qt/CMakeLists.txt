# SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
cmake_minimum_required(VERSION 3.22)

# One version for the whole program: the one of the Rust workspace.
get_filename_component(TOP "${CMAKE_CURRENT_SOURCE_DIR}/.." ABSOLUTE)
file(STRINGS "${TOP}/Cargo.toml" version_line REGEX "^version = " LIMIT_COUNT 1)
string(REGEX REPLACE ".*\"(.*)\".*" "\\1" CONFLUENCE_VERSION "${version_line}")

project(confluence-qt VERSION "${CONFLUENCE_VERSION}" LANGUAGES CXX)

if(NOT CMAKE_BUILD_TYPE)
    set(CMAKE_BUILD_TYPE RelWithDebInfo)
endif()
set(CMAKE_CXX_STANDARD 20)
set(CMAKE_CXX_STANDARD_REQUIRED ON)
set(CMAKE_CXX_EXTENSIONS OFF)

find_package(Qt6 6.8 REQUIRED COMPONENTS Core Gui Widgets Qml Quick Network DBus Svg Multimedia)
find_package(Python3 REQUIRED COMPONENTS Interpreter)
qt_standard_project_setup(REQUIRES 6.8)
include(GNUInstallDirs)

# The texts come from the table of the GTK interface, plus texts.json.
set(TEXTS "${CMAKE_CURRENT_BINARY_DIR}/texts.json")
set(I18N "${TOP}/crates/confluence-app/src/i18n.rs")
file(GLOB TEXT_USERS CONFIGURE_DEPENDS qml/*.qml src/*.cpp)
add_custom_command(
    OUTPUT "${TEXTS}"
    COMMAND Python3::Interpreter "${CMAKE_CURRENT_SOURCE_DIR}/tools/texts.py" "${TEXTS}" "${I18N}"
            "${CMAKE_CURRENT_SOURCE_DIR}/texts.json" "${CMAKE_CURRENT_SOURCE_DIR}/qml" "${CMAKE_CURRENT_SOURCE_DIR}/src"
    DEPENDS tools/texts.py texts.json "${I18N}" ${TEXT_USERS}
    VERBATIM)

file(GLOB SOURCES CONFIGURE_DEPENDS src/*.cpp src/*.h)
qt_add_executable(confluence-qt ${SOURCES})
target_compile_definitions(confluence-qt PRIVATE CONFLUENCE_VERSION="${CONFLUENCE_VERSION}" QT_NO_KEYWORDS)
target_compile_options(confluence-qt PRIVATE -Wall -Wextra)

file(GLOB QML_FILES RELATIVE "${CMAKE_CURRENT_SOURCE_DIR}" CONFIGURE_DEPENDS qml/*.qml)
foreach(file IN LISTS QML_FILES)
    get_filename_component(name "${file}" NAME)
    set_source_files_properties("${file}" PROPERTIES QT_RESOURCE_ALIAS "${name}")
endforeach()
set_source_files_properties(qml/Ui.qml qml/Pack.qml PROPERTIES QT_QML_SINGLETON_TYPE TRUE)
qt_add_qml_module(confluence-qt URI ConfluenceUi VERSION 1.0 NO_PLUGIN QML_FILES ${QML_FILES})

file(GLOB ICONS CONFIGURE_DEPENDS icons/*.svg "${TOP}/data/icons/hicolor/symbolic/apps/*.svg" "${TOP}/data/icons/*.svg")
foreach(file IN LISTS ICONS)
    get_filename_component(name "${file}" NAME)
    set_source_files_properties("${file}" PROPERTIES QT_RESOURCE_ALIAS "${name}")
endforeach()
qt_add_resources(confluence-qt icons PREFIX /icons FILES ${ICONS})
set_source_files_properties("${TEXTS}" PROPERTIES QT_RESOURCE_ALIAS texts.json)
qt_add_resources(confluence-qt texts PREFIX / FILES "${TEXTS}")

target_link_libraries(confluence-qt PRIVATE Qt6::Core Qt6::Gui Qt6::Widgets Qt6::Qml Qt6::Quick
    Qt6::Network Qt6::DBus Qt6::Svg Qt6::Multimedia)

install(TARGETS confluence-qt RUNTIME DESTINATION "${CMAKE_INSTALL_BINDIR}")
