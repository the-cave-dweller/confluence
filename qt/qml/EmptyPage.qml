// SPDX-License-Identifier: LicenseRef-Reserved-Commerce-Covenant-1.0
import QtQuick
import Confluence

// The same as `EmptyState`, in the middle of a place that may be too low for
// it.
Flickable {
    id: page
    property alias icon: state.icon
    property alias title: state.title
    property alias help: state.help
    property alias action: state.action
    signal acted()

    contentHeight: Math.max(height, state.height + 24)
    interactive: contentHeight > height
    boundsBehavior: Flickable.StopAtBounds
    clip: true
    EmptyState {
        id: state
        width: Math.min(page.width - 48, 320)
        x: Math.round((page.width - width) / 2)
        y: Math.round((page.contentHeight - height) / 2)
        onActed: page.acted()
    }
}
